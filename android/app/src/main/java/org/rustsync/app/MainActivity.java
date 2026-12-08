package org.rustsync.app;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.net.Uri;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.OpenableColumns;
import android.view.ViewGroup;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.file.Files;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class MainActivity extends Activity {
    static { System.loadLibrary("rustsync_android"); }
    private static native String start(String directory, String name);
    private static native String request(String json);
    private static native void stop();

    private static final ExecutorService WORK = Executors.newSingleThreadExecutor();
    private static final int IMPORT = 21, EXPORT = 22;
    private static final int INK = Color.rgb(24, 37, 52), MINT = Color.rgb(121, 233, 210);
    private static final int BACKGROUND = Color.rgb(241, 245, 248);
    private final Handler handler = new Handler(Looper.getMainLooper());
    private LinearLayout content, nav;
    private TextView subtitle;
    private ScrollView scroll;
    private File filesRoot;
    private JSONObject snapshot = new JSONObject();
    private boolean visible, pending, vietnamese;
    private WifiManager.MulticastLock multicast;
    private int page;
    private String importFolder, exportFile;

    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        filesRoot = new File(getFilesDir(), "folders");
        filesRoot.mkdirs();
        vietnamese = getResources().getConfiguration().getLocales().get(0).getLanguage().equals("vi");
        if (saved != null) { importFolder = saved.getString("import"); exportFile = saved.getString("export"); }
        getWindow().setStatusBarColor(INK);
        getWindow().setNavigationBarColor(INK);
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(BACKGROUND);
        LinearLayout masthead = stack(22);
        masthead.setBackgroundColor(INK);
        masthead.addView(text("RustSync", 31, Color.WHITE, true));
        subtitle = text(tr("Private file sync", "Đồng bộ tệp riêng tư"), 15, MINT, false);
        masthead.addView(subtitle);
        root.addView(masthead);
        nav = new LinearLayout(this);
        root.addView(nav);
        scroll = new ScrollView(this);
        content = stack(15);
        scroll.addView(content);
        root.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1));
        setContentView(root);
        renderNav();
        render();
    }

    @Override protected void onStart() {
        super.onStart();
        visible = true;
        WifiManager wifi = (WifiManager) getApplicationContext().getSystemService(WIFI_SERVICE);
        if (wifi != null) {
            multicast = wifi.createMulticastLock("RustSync");
            multicast.setReferenceCounted(false);
            multicast.acquire();
        }
        WORK.execute(() -> {
            try {
                JSONObject result = new JSONObject(start(getFilesDir().getAbsolutePath(), Build.MODEL));
                if (!result.optBoolean("ok")) throw new IOException(result.optString("error"));
                handler.post(this::refresh);
            } catch (Exception e) { report(e); }
        });
    }

    @Override protected void onStop() {
        visible = false;
        pending = false;
        handler.removeCallbacksAndMessages(null);
        if (multicast != null && multicast.isHeld()) multicast.release();
        WORK.execute(MainActivity::stop);
        super.onStop();
    }

    @Override protected void onSaveInstanceState(Bundle state) {
        state.putString("import", importFolder);
        state.putString("export", exportFile);
        super.onSaveInstanceState(state);
    }

    private String tr(String en, String vi) { return vietnamese ? vi : en; }
    private int dp(float value) { return (int)(getResources().getDisplayMetrics().density * value + .5f); }

    private LinearLayout stack(int padding) {
        LinearLayout view = new LinearLayout(this);
        view.setOrientation(LinearLayout.VERTICAL);
        int p = dp(padding);
        view.setPadding(p, p, p, p);
        return view;
    }

    private TextView text(String value, int size, int color, boolean bold) {
        TextView view = new TextView(this);
        view.setText(value);
        view.setTextSize(size);
        view.setTextColor(color);
        if (bold) view.setTypeface(Typeface.DEFAULT, Typeface.BOLD);
        return view;
    }

    private LinearLayout card(String title, String description) {
        LinearLayout view = stack(14);
        GradientDrawable style = new GradientDrawable();
        style.setColor(Color.WHITE);
        style.setCornerRadius(dp(14));
        style.setStroke(dp(1), Color.rgb(216, 225, 233));
        view.setBackground(style);
        view.addView(text(title, 19, INK, true));
        if (!description.isEmpty()) view.addView(text(description, 14, Color.rgb(75, 94, 110), false));
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(-1, -2);
        params.bottomMargin = dp(12);
        content.addView(view, params);
        return view;
    }

    private Button button(String label, Runnable action) {
        Button button = new Button(this);
        button.setAllCaps(false);
        button.setText(label);
        button.setOnClickListener(v -> action.run());
        return button;
    }

    private void act(LinearLayout area, String label, Runnable action) { area.addView(button(label, action)); }

    private JSONObject call(String cmd, String... args) throws Exception {
        JSONObject command = new JSONObject().put("cmd", cmd);
        for (int i = 0; i < args.length; i += 2) command.put(args[i], args[i + 1]);
        return send(command);
    }

    private JSONObject send(JSONObject command) throws Exception {
        JSONObject result = new JSONObject(request(command.toString()));
        if (!result.optBoolean("ok")) throw new IOException(result.optString("error"));
        return result;
    }

    private void command(String cmd, String... args) {
        WORK.execute(() -> {
            try { call(cmd, args); handler.post(this::refresh); }
            catch (Exception e) { report(e); }
        });
    }

    private void flag(String cmd, String idKey, String id, String field, boolean value, String device) {
        WORK.execute(() -> {
            try {
                JSONObject data = new JSONObject().put("cmd", cmd).put(idKey, id).put(field, value);
                if (device != null) data.put("device", device);
                send(data);
                handler.post(this::refresh);
            } catch (Exception e) { report(e); }
        });
    }

    private void report(Exception error) {
        handler.post(() -> { if (visible) Toast.makeText(this, error.getMessage(), Toast.LENGTH_LONG).show(); });
    }

    private void refresh() {
        if (!visible || pending) return;
        pending = true;
        WORK.execute(() -> {
            JSONObject updated = null;
            try { updated = call("snapshot").optJSONObject("result"); } catch (Exception ignored) {}
            JSONObject response = updated;
            handler.post(() -> {
                pending = false;
                if (!visible) return;
                if (response != null && !response.toString().equals(snapshot.toString())) {
                    snapshot = response;
                    JSONObject settings = snapshot.optJSONObject("settings");
                    if (settings != null && settings.has("lang")) {
                        boolean next = settings.optString("lang").equals("vi");
                        if (vietnamese != next) {
                            vietnamese = next;
                            renderNav();
                        }
                    }
                    if (page != 3 && page != 4) render();
                }
                handler.removeCallbacks(tick);
                handler.postDelayed(tick, 1800);
            });
        });
    }
    private final Runnable tick = this::refresh;

    private JSONArray array(String name) {
        JSONArray a = snapshot.optJSONArray(name);
        return a == null ? new JSONArray() : a;
    }

    private void renderNav() {
        subtitle.setText(tr("Private file sync", "Đồng bộ tệp riêng tư"));
        nav.removeAllViews();
        String[] labels = {tr("Folders", "Thư mục"), tr("Devices", "Thiết bị"), tr("Activity", "Hoạt động"), tr("Restore", "Khôi phục"), tr("Settings", "Cài đặt")};
        for (int i = 0; i < labels.length; i++) {
            final int target = i;
            Button b = button(labels[i], () -> { page = target; renderNav(); render(); scroll.scrollTo(0, 0); });
            b.setPadding(0, 0, 0, 0);
            b.setTextSize(11);
            b.setEnabled(page != target);
            nav.addView(b, new LinearLayout.LayoutParams(0, -2, 1));
        }
    }

    private void render() {
        int y = scroll.getScrollY();
        content.removeAllViews();
        switch (page) {
            case 0: folders(); break;
            case 1: devices(); break;
            case 2: activity(); break;
            case 3: restorePage(); break;
            default:
                LinearLayout settings = card("RustSync " + snapshot.optString("version"),
                    tr("Sync runs while RustSync is open. Use Export to keep a copy outside the app.", "Đồng bộ khi RustSync đang mở. Dùng Xuất để lưu bản sao bên ngoài ứng dụng."));
                act(settings, "English", () -> language("en"));
                act(settings, "Tiếng Việt", () -> language("vi"));
                act(settings, tr("Check releases", "Xem bản phát hành"), () -> startActivity(new Intent(Intent.ACTION_VIEW,
                    Uri.parse("https://github.com/tuancris/rustsync/releases"))));
        }
        if (y != 0) scroll.post(() -> scroll.scrollTo(0, y));
    }

    private void language(String value) {
        vietnamese = value.equals("vi");
        command("set_setting", "key", "lang", "value", value);
        renderNav();
        render();
    }

    private void folders() {
        act(card(tr("Folders", "Thư mục"), tr("Create a folder and import files, or accept a share from another device.",
            "Tạo thư mục rồi nhập tệp, hoặc nhận chia sẻ từ thiết bị khác.")), tr("New folder", "Thư mục mới"),
            () -> input(tr("Folder name", "Tên thư mục"), label -> {
                File folder = new File(filesRoot, java.util.UUID.randomUUID().toString());
                command("add_folder", "path", folder.getAbsolutePath(), "label", label);
            }));
        JSONArray offers = array("offers");
        for (int i = 0; i < offers.length(); i++) {
            JSONObject offer = offers.optJSONObject(i);
            String folder = offer.optString("folder_id"), peer = offer.optString("device_id");
            LinearLayout item = card(offer.optString("label"), offer.optString("device_name"));
            act(item, tr("Accept share", "Nhận chia sẻ"), () -> command("accept_offer",
                "folder", folder, "device", peer, "path", new File(filesRoot, java.util.UUID.randomUUID().toString()).getAbsolutePath()));
            act(item, tr("Dismiss", "Bỏ qua"), () -> command("ignore_offer", "folder", folder, "device", peer));
        }
        JSONArray folders = array("folders");
        for (int i = 0; i < folders.length(); i++) {
            JSONObject f = folders.optJSONObject(i);
            String id = f.optString("id"), path = f.optString("path");
            JSONObject state = f.optJSONObject("state");
            String kind = state == null ? "" : state.optString("kind");
            LinearLayout item = card(f.optString("label"), status(kind, state) + "  •  " + f.optLong("files") + tr(" files", " tệp"));
            act(item, tr("Import file", "Nhập tệp"), () -> {
                importFolder = path;
                Intent picker = new Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*").addCategory(Intent.CATEGORY_OPENABLE);
                startActivityForResult(picker, IMPORT);
            });
            act(item, tr("Export a file", "Xuất tệp"), () -> selectExport(new File(path)));
            act(item, tr("Share with device", "Chia sẻ với thiết bị"), () -> share(id, f.optJSONArray("devices")));
            boolean paused = kind.equals("Paused");
            act(item, paused ? tr("Resume", "Tiếp tục") : tr("Pause", "Tạm dừng"),
                () -> flag("pause_folder", "folder", id, "paused", !paused, null));
            if (f.optJSONArray("errors") != null && f.optJSONArray("errors").length() > 0) {
                JSONArray errors = f.optJSONArray("errors");
                act(item, tr("View sync errors", "Xem lỗi đồng bộ"), () -> {
                    StringBuilder details = new StringBuilder();
                    for (int n = 0; n < Math.min(12, errors.length()); n++) {
                        JSONObject e = errors.optJSONObject(n);
                        details.append(e.optString("path")).append(" — ").append(e.optString("error")).append('\n');
                    }
                    new AlertDialog.Builder(this).setMessage(details.toString()).setPositiveButton(android.R.string.ok, null).show();
                });
            }
            act(item, tr("Stop syncing folder", "Bỏ đồng bộ thư mục"), () ->
                confirm(tr("Stop sync? Files already exported stay on your phone.", "Ngừng đồng bộ? Tệp đã xuất vẫn được giữ trên điện thoại."),
                    () -> command("remove_folder", "folder", id)));
            if (kind.equals("NeedsConfirm")) act(item, tr("Review deletions", "Duyệt thao tác xóa"),
                () -> confirm(tr("Move synced deletions to the restore bin?", "Chuyển tệp bị xóa tới thùng khôi phục?"),
                    () -> command("allow_deletions", "folder", id)));
        }
    }

    private String status(String kind, JSONObject state) {
        switch (kind) {
            case "UpToDate": return tr("Up to date", "Đã đồng bộ");
            case "Waiting": return tr("Waiting for device", "Đang chờ thiết bị");
            case "Paused": return tr("Paused", "Đã tạm dừng");
            case "Scanning": return tr("Scanning", "Đang quét");
            case "Syncing": return tr("Syncing", "Đang đồng bộ");
            case "NeedsConfirm": return state.optLong("detail") + tr(" deletions need approval", " mục cần duyệt xóa");
            case "Error": return state.optString("detail");
            default: return "";
        }
    }

    private void share(String folder, JSONArray current) {
        JSONArray peers = array("devices");
        if (peers.length() == 0) {
            Toast.makeText(this, tr("Pair a device first.", "Hãy ghép đôi thiết bị trước."), Toast.LENGTH_SHORT).show();
            return;
        }
        String[] names = new String[peers.length()];
        boolean[] active = new boolean[names.length];
        for (int i = 0; i < names.length; i++) {
            JSONObject device = peers.optJSONObject(i);
            if (current != null) {
                for (int j = 0; j < current.length(); j++) active[i] |= current.optString(j).equals(device.optString("id"));
            }
            names[i] = (active[i] ? tr("Stop sharing with ", "Ngừng chia sẻ với ") : tr("Share with ", "Chia sẻ với ")) + device.optString("name");
        }
        new AlertDialog.Builder(this).setItems(names, (d, n) ->
            flag("share_folder", "folder", folder, "share", !active[n], peers.optJSONObject(n).optString("id"))).show();
    }

    private void devices() {
        JSONObject pairing = snapshot.optJSONObject("pairing");
        JSONObject detail = pairing == null ? null : pairing.optJSONObject("detail");
        String code = detail == null ? "" : detail.optString("code");
        String status = pairing == null ? "" : pairing.optString("state");
        String note = tr("Generate a code on one device and enter it on the other.", "Tạo mã trên một thiết bị rồi nhập trên thiết bị kia.");
        if (!code.isEmpty()) note = code;
        else if (status.equals("Joining")) note = tr("Connecting…", "Đang kết nối…");
        else if (status.equals("Failed")) note = pairing.optString("detail");
        else if (status.equals("Done") && detail != null) note = tr("Paired with ", "Đã ghép đôi với ") + detail.optString("device");
        LinearLayout pair = card(tr("Pair a device", "Ghép đôi thiết bị"), note);
        act(pair, tr("Generate code", "Tạo mã"), () -> command("start_pairing"));
        if (!code.isEmpty()) {
            act(pair, tr("Copy code", "Sao chép mã"), () ->
                ((ClipboardManager)getSystemService(CLIPBOARD_SERVICE)).setPrimaryClip(ClipData.newPlainText("RustSync", code)));
            act(pair, tr("Cancel invitation", "Hủy lời mời"), () -> command("cancel_pairing"));
        }
        act(pair, tr("Enter a code", "Nhập mã"), () -> input(tr("Pairing code", "Mã ghép đôi"), value -> command("join_pairing", "code", value)));
        JSONArray peers = array("devices");
        for (int i = 0; i < peers.length(); i++) {
            JSONObject peer = peers.optJSONObject(i);
            String connection = peer.optBoolean("online") ? peer.optString("link") : tr("Offline", "Ngoại tuyến");
            LinearLayout item = card(peer.optString("name"), peer.optString("short") + "  •  " + connection);
            act(item, tr("Forget device", "Quên thiết bị"), () -> confirm(tr("Forget this device?", "Quên thiết bị này?"),
                () -> command("remove_device", "device", peer.optString("id"))));
        }
    }

    private void activity() {
        JSONArray events = array("events");
        if (events.length() == 0) card(tr("Activity", "Hoạt động"), tr("Recent transfers appear here.", "Lịch sử đồng bộ sẽ hiện ở đây."));
        for (int i = 0; i < events.length(); i++) {
            JSONObject e = events.optJSONObject(i);
            card(e.optString("kind") + "  " + e.optString("path"), e.optString("folder") + "  " + e.optString("detail"));
        }
    }

    private void restorePage() {
        card(tr("Restore bin", "Thùng khôi phục"), tr("Previous versions are kept for 30 days.", "Bản cũ được giữ trong 30 ngày."));
        WORK.execute(() -> {
            try {
                JSONArray entries = call("trash").optJSONArray("result");
                handler.post(() -> {
                    if (!visible || page != 3 || entries == null) return;
                    for (int i = 0; i < entries.length(); i++) {
                        JSONObject item = entries.optJSONObject(i);
                        act(card(item.optString("path"), item.optString("folder") + "  •  " + item.optString("day")),
                            tr("Restore", "Khôi phục"), () -> {
                                command("restore", "folder", item.optString("folder_id"), "day", item.optString("day"), "path", item.optString("path"));
                                render();
                            });
                    }
                });
            } catch (Exception e) { report(e); }
        });
    }

    private void input(String title, java.util.function.Consumer<String> next) {
        EditText field = new EditText(this);
        field.setSingleLine(true);
        new AlertDialog.Builder(this).setTitle(title).setView(field)
            .setNegativeButton(android.R.string.cancel, null).setPositiveButton(android.R.string.ok, (d, n) -> {
                String value = field.getText().toString().trim();
                if (!value.isEmpty()) next.accept(value);
            }).show();
    }

    private void confirm(String title, Runnable action) {
        new AlertDialog.Builder(this).setTitle(title).setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(android.R.string.ok, (d, n) -> action.run()).show();
    }

    private void selectExport(File folder) {
        File[] listed = folder.listFiles(f -> !f.getName().equalsIgnoreCase(".rustsync"));
        if (listed == null || listed.length == 0) {
            Toast.makeText(this, tr("This folder is empty.", "Thư mục đang trống."), Toast.LENGTH_SHORT).show();
            return;
        }
        java.util.Arrays.sort(listed, java.util.Comparator.comparing(File::getName, String.CASE_INSENSITIVE_ORDER));
        String[] names = java.util.Arrays.stream(listed).map(f -> (f.isDirectory() ? "▸ " : "") + f.getName()).toArray(String[]::new);
        new AlertDialog.Builder(this).setTitle(folder.getParentFile().equals(filesRoot) ? tr("Choose a file", "Chọn tệp") : folder.getName())
            .setItems(names, (d, n) -> {
                File f = listed[n];
                if (f.isDirectory()) selectExport(f);
                else {
                    exportFile = f.getAbsolutePath();
                    startActivityForResult(new Intent(Intent.ACTION_CREATE_DOCUMENT).setType("application/octet-stream")
                        .addCategory(Intent.CATEGORY_OPENABLE).putExtra(Intent.EXTRA_TITLE, f.getName()), EXPORT);
                }
            }).show();
    }

    @Override protected void onActivityResult(int code, int result, Intent data) {
        super.onActivityResult(code, result, data);
        if (result != RESULT_OK || data == null || data.getData() == null) return;
        Uri uri = data.getData();
        String path = code == IMPORT ? importFolder : exportFile;
        if ((code != IMPORT && code != EXPORT) || path == null) return;
        WORK.execute(() -> {
            try {
                if (code == IMPORT) {
                    String name = "Imported file";
                    try (android.database.Cursor cursor = getContentResolver().query(uri, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
                        if (cursor != null && cursor.moveToFirst()) name = cursor.getString(0);
                    }
                    if (name == null || name.isEmpty() || name.equals(".") || name.equals("..") || name.equalsIgnoreCase(".rustsync")
                        || name.indexOf('/') >= 0 || name.indexOf('\\') >= 0) throw new IOException("Invalid file name");
                    File dest = new File(path, name);
                    File staging = new File(new File(path, ".rustsync"), "import");
                    if (!staging.isDirectory() && !staging.mkdirs()) throw new IOException("Could not create an import staging directory");
                    File partial = File.createTempFile("import-", ".tmp", staging);
                    try {
                        try (InputStream in = getContentResolver().openInputStream(uri); OutputStream out = Files.newOutputStream(partial.toPath())) {
                            if (in == null) throw new IOException("Could not open the selected file");
                            transfer(in, out);
                        }
                        Files.move(partial.toPath(), dest.toPath());
                    } finally { partial.delete(); }
                } else {
                    try (InputStream in = Files.newInputStream(new File(path).toPath()); OutputStream out = getContentResolver().openOutputStream(uri)) {
                        if (out == null) throw new IOException("Could not write the selected file");
                        transfer(in, out);
                    }
                }
                handler.post(this::refresh);
            } catch (Exception e) { report(e); }
        });
    }

    private static void transfer(InputStream in, OutputStream out) throws IOException {
        byte[] buffer = new byte[128 * 1024];
        for (int read; (read = in.read(buffer)) != -1; ) out.write(buffer, 0, read);
    }
}