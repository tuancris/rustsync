import AppKit

private typealias Object = [String: Any]

private func unpack(_ buffer: UnsafeMutablePointer<CChar>?) -> Object {
    guard let buffer else { return ["ok": false, "error": "Empty response from Rust"] }
    defer { rustsync_free(buffer) }
    let data = Data(String(cString: buffer).utf8)
    return (try? JSONSerialization.jsonObject(with: data)) as? Object ?? [:]
}

private func request(_ fields: Object) -> Object {
    guard let data = try? JSONSerialization.data(withJSONObject: fields),
          let text = String(data: data, encoding: .utf8) else { return [:] }
    return text.withCString { unpack(rustsync_request($0)) }
}

private final class Action: NSObject {
    let run: () -> Void
    init(_ run: @escaping () -> Void) { self.run = run }
    @objc func call(_ sender: Any?) { run() }
}

private final class Desktop: NSObject, NSApplicationDelegate, NSWindowDelegate {
    private var window: NSWindow?
    private var header = NSStackView()
    private var nav = NSStackView()
    private var document = NSStackView()
    private let queue = DispatchQueue(label: "org.rustsync.requests", qos: .utility)
    private var actions: [Action] = []
    private var chromeActions: [Action] = []
    private var menuActions: [Action] = []
    private var timer: Timer?
    private var updateTimer: Timer?
    private var statusItem: NSStatusItem?
    private var snapshot: Object = [:]
    private var fingerprint = Data()
    private var focusedPage = 0
    private var rendering = false
    private var reviewGeneration = 0
    private let smoke = CommandLine.arguments.contains("--smoke")
    private var vietnamese = Locale.preferredLanguages.first?.hasPrefix("vi") == true
    private var updateMessage = ""
    private var started = false
    private let ink = NSColor(srgbRed: 0.094, green: 0.145, blue: 0.204, alpha: 1)
    private let mint = NSColor(srgbRed: 0.475, green: 0.914, blue: 0.824, alpha: 1)
    private let surface = NSColor(name: nil) { appearance in
        let dark = appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
        return dark ? NSColor(srgbRed: 0.11, green: 0.14, blue: 0.18, alpha: 1)
                    : NSColor(srgbRed: 0.947, green: 0.96, blue: 0.976, alpha: 1)
    }

    private func tr(_ en: String, _ vi: String) -> String { vietnamese ? vi : en }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let started = unpack(rustsync_start())
        guard started["ok"] as? Bool == true else {
            if smoke {
                fputs((started["error"] as? String ?? "Could not start RustSync") + "\n", stderr)
                exit(1)
            }
            error(started["error"] as? String ?? "Could not start RustSync")
            NSApp.terminate(nil)
            return
        }
        self.started = true
        if let initial = request(["cmd": "snapshot"])["result"] as? Object {
            snapshot = initial
            readSettings()
        }
        buildMenu()
        show()
        timer = Timer.scheduledTimer(withTimeInterval: 1.4, repeats: true) { [weak self] _ in self?.refresh() }
        if smoke {
            for page in 0...4 {
                focusedPage = page
                render()
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.1) { NSApp.terminate(nil) }
        } else {
            checkUpdates(manual: false)
            updateTimer = Timer.scheduledTimer(withTimeInterval: 21600, repeats: true) { [weak self] _ in self?.checkUpdates(manual: false) }
        }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        show()
        return true
    }

    func applicationWillTerminate(_ notification: Notification) {
        timer?.invalidate()
        updateTimer?.invalidate()
        if started { queue.sync { rustsync_stop() } }
    }

    func windowWillClose(_ notification: Notification) {
        // Reuse the UI model, but let AppKit release the window and controls.
        window = nil
        header = NSStackView()
        nav = NSStackView()
        document = NSStackView()
        actions.removeAll()
        chromeActions.removeAll()
    }

    private func buildMenu() {
        menuActions.removeAll()
        let main = NSMenu()
        let appMenu = NSMenuItem()
        let application = NSMenu()
        application.addItem(withTitle: tr("Quit RustSync", "Thoát RustSync"), action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appMenu.submenu = application
        main.addItem(appMenu)
        let editMenu = NSMenuItem()
        let edit = NSMenu(title: tr("Edit", "Sửa"))
        edit.addItem(withTitle: tr("Copy", "Sao chép"), action: Selector(("copy:")), keyEquivalent: "c")
        edit.addItem(withTitle: tr("Paste", "Dán"), action: Selector(("paste:")), keyEquivalent: "v")
        edit.addItem(withTitle: tr("Select All", "Chọn tất cả"), action: Selector(("selectAll:")), keyEquivalent: "a")
        editMenu.submenu = edit
        main.addItem(editMenu)
        NSApp.mainMenu = main

        if statusItem == nil { statusItem = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength) }
        let symbol = NSImage(systemSymbolName: "arrow.left.arrow.right", accessibilityDescription: "RustSync")
        statusItem?.button?.image = symbol
        statusItem?.button?.toolTip = "RustSync"
        let menu = NSMenu()
        let showAction = Action { [weak self] in self?.show() }
        let open = NSMenuItem(title: tr("Open RustSync", "Mở RustSync"), action: #selector(Action.call(_:)), keyEquivalent: "")
        open.target = showAction
        menuActions.append(showAction)
        menu.addItem(open)
        menu.addItem(NSMenuItem.separator())
        let quit = NSMenuItem(title: tr("Quit", "Thoát"), action: #selector(NSApplication.terminate(_:)), keyEquivalent: "")
        quit.target = NSApp
        menu.addItem(quit)
        statusItem?.menu = menu
    }

    private func show() {
        if let window {
            window.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }
        let frame = NSRect(x: 0, y: 0, width: 880, height: 640)
        let window = NSWindow(contentRect: frame, styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        window.title = "RustSync"
        window.minSize = NSSize(width: 640, height: 460)
        window.isReleasedWhenClosed = false
        window.delegate = self
        self.window = window

        let root = vertical(spacing: 0)
        root.wantsLayer = true
        root.layer?.backgroundColor = surface.cgColor
        let view = NSView()
        view.addSubview(root)
        pin(root, inside: view)
        window.contentView = view

        header = vertical(spacing: 5)
        header.edgeInsets = NSEdgeInsets(top: 17, left: 26, bottom: 18, right: 26)
        header.wantsLayer = true
        header.layer?.backgroundColor = ink.cgColor
        root.addArrangedSubview(header)
        header.widthAnchor.constraint(equalTo: root.widthAnchor).isActive = true

        nav = NSStackView()
        nav.orientation = .horizontal
        nav.distribution = .fillEqually
        nav.edgeInsets = NSEdgeInsets(top: 9, left: 20, bottom: 7, right: 20)
        root.addArrangedSubview(nav)
        nav.widthAnchor.constraint(equalTo: root.widthAnchor).isActive = true

        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = false
        document = vertical(spacing: 14)
        document.edgeInsets = NSEdgeInsets(top: 14, left: 24, bottom: 16, right: 24)
        let scrolled = NSView()
        scrolled.addSubview(document)
        scrolled.translatesAutoresizingMaskIntoConstraints = false
        pin(document, inside: scrolled)
        scroll.documentView = scrolled
        scroll.contentView.postsBoundsChangedNotifications = true
        scrolled.widthAnchor.constraint(equalTo: scroll.contentView.widthAnchor).isActive = true
        root.addArrangedSubview(scroll)
        scroll.widthAnchor.constraint(equalTo: root.widthAnchor).isActive = true
        scroll.setContentHuggingPriority(.defaultLow, for: .vertical)
        window.center()
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        renderChrome()
        render()
    }

    private func pin(_ child: NSView, inside parent: NSView) {
        child.translatesAutoresizingMaskIntoConstraints = false
        NSLayoutConstraint.activate([
            child.topAnchor.constraint(equalTo: parent.topAnchor),
            child.leadingAnchor.constraint(equalTo: parent.leadingAnchor),
            child.trailingAnchor.constraint(equalTo: parent.trailingAnchor),
            child.bottomAnchor.constraint(equalTo: parent.bottomAnchor)
        ])
    }

    private func vertical(spacing: CGFloat) -> NSStackView {
        let stack = NSStackView()
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = spacing
        return stack
    }

    private func clear(_ stack: NSStackView) {
        for view in stack.arrangedSubviews {
            stack.removeArrangedSubview(view)
            view.removeFromSuperview()
        }
    }

    private func renderChrome() {
        clear(header)
        clear(nav)
        chromeActions.removeAll()
        header.addArrangedSubview(label("RustSync", size: 33, color: .white, weight: .bold))
        header.addArrangedSubview(label(tr("Private file sync", "Đồng bộ tệp riêng tư"), size: 15, color: mint))
        let titles = [tr("Folders", "Thư mục"), tr("Devices", "Thiết bị"), tr("Activity", "Hoạt động"), tr("Restore", "Khôi phục"), tr("Settings", "Cài đặt")]
        for (index, title) in titles.enumerated() {
            let action = Action { [weak self] in
                guard let self else { return }
                self.focusedPage = index
                self.renderChrome()
                self.render()
            }
            chromeActions.append(action)
            let button = NSButton(title: title, target: action, action: #selector(Action.call(_:)))
            button.bezelStyle = .rounded
            button.isEnabled = focusedPage != index
            nav.addArrangedSubview(button)
        }
    }

    private func label(_ text: String, size: CGFloat = 14, color: NSColor = .labelColor, weight: NSFont.Weight = .regular) -> NSTextField {
        let field = NSTextField(wrappingLabelWithString: text)
        field.font = .systemFont(ofSize: size, weight: weight)
        field.textColor = color
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return field
    }

    @discardableResult private func card(_ title: String, _ detail: String = "") -> NSStackView {
        let stack = vertical(spacing: 7)
        stack.edgeInsets = NSEdgeInsets(top: 15, left: 17, bottom: 15, right: 17)
        stack.wantsLayer = true
        stack.layer?.backgroundColor = NSColor.controlBackgroundColor.cgColor
        stack.layer?.borderColor = NSColor.separatorColor.cgColor
        stack.layer?.borderWidth = 1
        stack.layer?.cornerRadius = 12
        stack.addArrangedSubview(label(title, size: 20, weight: .semibold))
        if !detail.isEmpty { stack.addArrangedSubview(label(detail, color: .secondaryLabelColor)) }
        document.addArrangedSubview(stack)
        stack.leadingAnchor.constraint(equalTo: document.leadingAnchor, constant: 24).isActive = true
        stack.trailingAnchor.constraint(equalTo: document.trailingAnchor, constant: -24).isActive = true
        return stack
    }

    private func button(_ title: String, in stack: NSStackView, run: @escaping () -> Void) {
        let target = Action(run)
        actions.append(target)
        stack.addArrangedSubview(NSButton(title: title, target: target, action: #selector(Action.call(_:))))
    }

    private func buttons(_ stack: NSStackView) -> NSStackView {
        let row = NSStackView()
        row.orientation = .horizontal
        row.spacing = 6
        stack.addArrangedSubview(row)
        return row
    }

    private func readSettings() {
        if let value = (snapshot["settings"] as? [String: String])?["lang"] {
            vietnamese = value == "vi"
        }
    }

    private func refresh() {
        guard window != nil, !rendering else { return }
        rendering = true
        queue.async { [weak self] in
            let s = request(["cmd": "snapshot"])["result"] as? Object
            let digest = s.flatMap { try? JSONSerialization.data(withJSONObject: $0, options: .sortedKeys) }
            DispatchQueue.main.async {
                guard let self else { return }
                self.rendering = false
                guard let s, let digest, digest != self.fingerprint else { return }
                self.snapshot = s
                self.fingerprint = digest
                let old = self.vietnamese
                self.readSettings()
                if old != self.vietnamese { self.buildMenu(); self.renderChrome() }
                if self.focusedPage < 3 || old != self.vietnamese { self.render() }
            }
        }
    }

    private func command(_ cmd: String, _ fields: Object = [:], then: (() -> Void)? = nil) {
        var message = fields
        message["cmd"] = cmd
        let payload = message
        queue.async { [weak self] in
            let result = request(payload)
            DispatchQueue.main.async {
                guard let self else { return }
                if result["ok"] as? Bool == true {
                    then?()
                    self.refresh()
                } else {
                    self.error(result["error"] as? String ?? "Unexpected response")
                }
            }
        }
    }

    private func render() {
        guard window != nil else { return }
        clear(document)
        actions.removeAll()
        reviewGeneration += 1
        switch focusedPage {
        case 0: folders()
        case 1: devices()
        case 2: history()
        case 3: restore()
        default: settings()
        }
    }

    private func value(_ item: Object, _ key: String) -> String { item[key] as? String ?? "" }

    private func folders() {
        let tools = card(tr("Folders", "Thư mục"), tr("Add a folder or accept a share from a paired device.",
                                                       "Thêm thư mục hoặc nhận lời mời từ thiết bị đã ghép đôi."))
        let actions = buttons(tools)
        button(tr("Add folder", "Thêm thư mục"), in: actions) { [weak self] in
            self?.folderPicker { path in self?.command("add_folder", ["path": path]) }
        }
        button(tr("Sync now", "Đồng bộ ngay"), in: actions) { [weak self] in self?.command("rescan") }
        for offer in snapshot["offers"] as? [Object] ?? [] {
            let inputs: Object = ["folder": value(offer, "folder_id"), "device": value(offer, "device_id")]
            let row = buttons(card(value(offer, "label"), tr("Shared by ", "Được chia sẻ bởi ") + value(offer, "device_name")))
            let destinationPrompt = tr("Choose where to save the shared folder", "Chọn nơi lưu thư mục được chia sẻ")
            button(tr("Accept", "Chấp nhận"), in: row) { [weak self] in
                self?.folderPicker(prompt: destinationPrompt) { path in
                    self?.command("accept_offer", inputs.merging(["path": path]) { _, new in new })
                }
            }
            button(tr("Dismiss", "Bỏ qua"), in: row) { [weak self] in self?.command("ignore_offer", inputs) }
        }
        for folder in snapshot["folders"] as? [Object] ?? [] {
            let id = value(folder, "id")
            let path = value(folder, "path")
            let state = folder["state"] as? Object ?? [:]
            let kind = value(state, "kind")
            let info = status(state) + "  •  " + String(folder["files"] as? Int ?? 0) + tr(" files", " tệp") + "\n" + path
            let box = card(value(folder, "label"), info)
            let row = buttons(box)
            button(tr("Open", "Mở"), in: row) { NSWorkspace.shared.open(URL(fileURLWithPath: path)) }
            button(tr("Share", "Chia sẻ"), in: row) { [weak self] in self?.share(id, folder["devices"] as? [String] ?? []) }
            button(kind == "Paused" ? tr("Resume", "Tiếp tục") : tr("Pause", "Tạm dừng"), in: row) { [weak self] in
                self?.command("pause_folder", ["folder": id, "paused": kind != "Paused"])
            }
            button(tr("Remove", "Bỏ đồng bộ"), in: row) { [weak self] in
                self?.confirm(self?.tr("Stop sync? Files stay on this Mac.", "Ngừng đồng bộ? Tệp vẫn được giữ trên máy.") ?? "") {
                    self?.command("remove_folder", ["folder": id])
                }
            }
            if kind == "NeedsConfirm" {
                button(tr("Review deletions", "Duyệt thao tác xóa"), in: box) { [weak self] in
                    self?.confirm(self?.tr("Move these files to the restore bin?", "Chuyển các tệp vào thùng khôi phục?") ?? "") {
                        self?.command("allow_deletions", ["folder": id])
                    }
                }
            }
            if let errors = folder["errors"] as? [Object], !errors.isEmpty {
                let details = errors.prefix(12).map { value($0, "path") + " — " + value($0, "error") }.joined(separator: "\n")
                button(tr("View errors", "Xem lỗi"), in: box) { [weak self] in self?.error(details) }
            }
        }
    }

    private func status(_ state: Object) -> String {
        switch value(state, "kind") {
        case "UpToDate": return tr("Up to date", "Đã đồng bộ")
        case "Scanning": return tr("Scanning", "Đang quét")
        case "Syncing": return tr("Syncing", "Đang đồng bộ")
        case "Waiting": return tr("Waiting for device", "Đang chờ thiết bị")
        case "Paused": return tr("Paused", "Đã tạm dừng")
        case "NeedsConfirm": return String(state["detail"] as? Int ?? 0) + tr(" deletions need approval", " mục cần duyệt xóa")
        case "Error": return value(state, "detail")
        default: return ""
        }
    }

    private func share(_ folder: String, _ shared: [String]) {
        guard let window else { return }
        let peers = snapshot["devices"] as? [Object] ?? []
        guard !peers.isEmpty else { error(tr("Pair a device first.", "Hãy ghép đôi một thiết bị trước.")); return }
        let alert = NSAlert()
        alert.messageText = tr("Share with a device", "Chia sẻ với thiết bị")
        let popup = NSPopUpButton(frame: NSRect(x: 0, y: 0, width: 280, height: 26))
        popup.addItems(withTitles: peers.enumerated().map { index, peer in
            let verb = shared.contains(value(peer, "id")) ? tr("Stop sharing with ", "Ngừng chia sẻ với ") : tr("Share with ", "Chia sẻ với ")
            return verb + value(peer, "name") + " · " + value(peer, "short")
        })
        alert.accessoryView = popup
        alert.addButton(withTitle: tr("Apply", "Áp dụng"))
        alert.addButton(withTitle: tr("Cancel", "Hủy"))
        alert.beginSheetModal(for: window) { [weak self] result in
            guard result == .alertFirstButtonReturn, peers.indices.contains(popup.indexOfSelectedItem) else { return }
            let chosen = peers[popup.indexOfSelectedItem]["id"] as? String ?? ""
            self?.command("share_folder", ["folder": folder, "device": chosen, "share": !shared.contains(chosen)])
        }
    }

    private func devices() {
        let pair = snapshot["pairing"] as? Object ?? [:]
        let fields = pair["detail"] as? Object ?? [:]
        let code = value(fields, "code")
        var message = tr("Generate a code on one device and enter it on the other.", "Tạo mã trên một thiết bị rồi nhập trên thiết bị kia.")
        switch value(pair, "state") {
        case "Hosting": message = code
        case "Joining": message = tr("Connecting…", "Đang kết nối…")
        case "Done": message = tr("Paired with ", "Đã ghép đôi với ") + value(fields, "device")
        case "Failed": message = value(pair, "detail")
        default: break
        }
        let box = buttons(card(tr("Pair a device", "Ghép đôi thiết bị"), message))
        button(tr("Generate code", "Tạo mã"), in: box) { [weak self] in self?.command("start_pairing") }
        button(tr("Enter code", "Nhập mã"), in: box) { [weak self] in self?.joinDialog() }
        if !code.isEmpty {
            button(tr("Copy code", "Sao chép mã"), in: box) {
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(code, forType: .string)
            }
            button(tr("Cancel", "Hủy"), in: box) { [weak self] in self?.command("cancel_pairing") }
        }
        for peer in snapshot["devices"] as? [Object] ?? [] {
            let id = value(peer, "id")
            let link = peer["online"] as? Bool == true
                ? (value(peer, "link") == "relay" ? tr("Relay", "Qua relay") : tr("Direct", "Trực tiếp"))
                : tr("Offline", "Ngoại tuyến")
            let box = card(value(peer, "name"), link + "  •  " + value(peer, "short"))
            button(tr("Forget device", "Quên thiết bị"), in: box) { [weak self] in
                self?.confirm(self?.tr("Forget this device?", "Quên thiết bị này?") ?? "") {
                    self?.command("remove_device", ["device": id])
                }
            }
        }
    }

    private func history() {
        let events = snapshot["events"] as? [Object] ?? []
        if events.isEmpty { card(tr("Activity", "Hoạt động"), tr("Recent transfers appear here.", "Lịch sử đồng bộ sẽ hiện ở đây.")) }
        for e in events {
            card(value(e, "kind") + "  " + value(e, "path"), value(e, "folder") + "  " + value(e, "detail"))
        }
    }

    private func restore() {
        card(tr("Restore bin", "Thùng khôi phục"), tr("Files replaced or removed by sync are kept for 30 days.",
                                                      "Tệp bị thay thế hoặc xóa do đồng bộ được giữ trong 30 ngày."))
        let revision = reviewGeneration
        queue.async { [weak self] in
            let entries = request(["cmd": "trash"])["result"] as? [Object] ?? []
            DispatchQueue.main.async {
                guard let self, self.window != nil, self.focusedPage == 3, self.reviewGeneration == revision else { return }
                for entry in entries {
                    let path = self.value(entry, "path")
                    let fields: Object = ["path": path, "folder": self.value(entry, "folder_id"), "day": self.value(entry, "day")]
                    let box = self.card(path, self.value(entry, "folder") + "  •  " + self.value(entry, "day"))
                    self.button(self.tr("Restore", "Khôi phục"), in: box) { [weak self] in
                        self?.command("restore", fields) { self?.render() }
                    }
                }
            }
        }
    }

    private func settings() {
        let box = card("RustSync " + value(snapshot, "version"), value(snapshot, "device_name") + "  •  " + value(snapshot, "device_short"))
        let languages = buttons(box)
        for (lang, title) in [("en", "English"), ("vi", "Tiếng Việt")] {
            button(title, in: languages) { [weak self] in self?.command("set_setting", ["key": "lang", "value": lang]) }
        }
        let updates = card(tr("Updates", "Bản cập nhật"), updateMessage)
        let row = buttons(updates)
        button(tr("Check now", "Kiểm tra ngay"), in: row) { [weak self] in self?.checkUpdates(manual: true) }
        button(tr("Open releases", "Mở bản phát hành"), in: row) {
            if let url = URL(string: "https://github.com/tuancris/rustsync/releases") { NSWorkspace.shared.open(url) }
        }
    }

    private func checkUpdates(manual: Bool) {
        queue.async { [weak self] in
            let result = unpack(rustsync_update())
            DispatchQueue.main.async {
                guard let self else { return }
                if let version = result["version"] as? String {
                    self.updateMessage = self.tr("Update available · v", "Có bản cập nhật · v") + version
                    self.statusItem?.button?.toolTip = self.updateMessage
                } else if result["ok"] as? Bool == true {
                    self.updateMessage = self.tr("You have the latest version.", "Bạn đang dùng bản mới nhất.")
                } else if manual {
                    self.updateMessage = result["error"] as? String ?? "Could not check for updates"
                }
                if self.focusedPage == 4 { self.render() }
            }
        }
    }

    private func error(_ message: String) {
        let alert = NSAlert()
        alert.messageText = "RustSync"
        alert.informativeText = message
        if let window { alert.beginSheetModal(for: window) }
        else { alert.runModal() }
    }

    private func confirm(_ message: String, run: @escaping () -> Void) {
        guard let window else { return }
        let alert = NSAlert()
        alert.messageText = message
        alert.addButton(withTitle: tr("Cancel", "Hủy"))
        alert.addButton(withTitle: tr("Continue", "Tiếp tục"))
        alert.beginSheetModal(for: window) { if $0 == .alertSecondButtonReturn { run() } }
    }

    private func folderPicker(prompt: String? = nil, _ run: @escaping (String) -> Void) {
        guard let window else { return }
        let picker = NSOpenPanel()
        if let prompt { picker.message = prompt }
        picker.canChooseDirectories = true
        picker.canChooseFiles = false
        picker.canCreateDirectories = true
        picker.beginSheetModal(for: window) { if $0 == .OK, let url = picker.url { run(url.path) } }
    }

    private func joinDialog() {
        guard let window else { return }
        let alert = NSAlert()
        alert.messageText = tr("Enter pairing code", "Nhập mã ghép đôi")
        let text = NSTextField(frame: NSRect(x: 0, y: 0, width: 300, height: 26))
        alert.accessoryView = text
        alert.window.initialFirstResponder = text
        alert.addButton(withTitle: tr("Join", "Ghép đôi"))
        alert.addButton(withTitle: tr("Cancel", "Hủy"))
        alert.beginSheetModal(for: window) { [weak self] result in
            if result == .alertFirstButtonReturn { self?.command("join_pairing", ["code": text.stringValue]) }
        }
    }
}

@main private enum RustSyncApp {
    static func main() {
        let app = NSApplication.shared
        app.setActivationPolicy(.regular)
        let delegate = Desktop()
        app.delegate = delegate
        withExtendedLifetime(delegate) { app.run() }
    }
}