package org.rustsync.app;

import android.app.Activity;
import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.res.ColorStateList;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.net.Uri;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.provider.OpenableColumns;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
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
import java.text.DateFormat;
import java.util.Date;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

public final class MainActivity extends Activity {
    private static String loadError;
    static {
        try { System.loadLibrary("rustsync_android"); }
        catch (Throwable t) { loadError = String.valueOf(t.getMessage()); }
    }
    private static native void initContext(Context context);
    private static native void init(Context context);
    private static native String start(String directory, String name);
    private static native String request(String json);
    private static native void stop();

    private static final ExecutorService WORK = Executors.newSingleThreadExecutor();
    private static final int IMPORT = 21, EXPORT = 22;

    // Palette shared with the desktop apps (dark, NetPilot style).
    private static final int BG = Color.rgb(13, 17, 23), SURFACE = Color.rgb(23, 28, 36),
        RAISED = Color.rgb(31, 38, 49), BORDER = Color.rgb(42, 50, 64), TEXT = Color.rgb(232, 237, 243),
        MUTED = Color.rgb(138, 151, 168), ACCENT = Color.rgb(79, 140, 255), ACCENT2 = Color.rgb(45, 212, 191),
        GREEN = Color.rgb(52, 211, 153), AMBER = Color.rgb(251, 191, 36), RED = Color.rgb(248, 113, 113);

    private final Handler handler = new Handler(Looper.getMainLooper());
    private LinearLayout content, nav;
    private TextView pageTitle, statusLine;
    private View statusDot;
    private ScrollView scroll;
    private File filesRoot;
    private JSONObject snapshot = new JSONObject();
    private boolean visible, pending, vietnamese, started;
    private String startError;
    private WifiManager.MulticastLock multicast;
    private int page;
    private static final String MISSING_MARKER = "folder marker (.rustsync) is missing";
    private String importFolder, importFolderId, exportFile;

    @Override public void onCreate(Bundle saved) {
        super.onCreate(saved);
        filesRoot = new File(getFilesDir(), "folders");
        filesRoot.mkdirs();
        vietnamese = getResources().getConfiguration().getLocales().get(0).getLanguage().equals("vi");
        if (saved != null) {
            importFolder = saved.getString("import");
            importFolderId = saved.getString("importId");
            exportFile = saved.getString("export");
            page = saved.getInt("page");
        }
        if (loadError == null) {
            try { initContext(getApplicationContext()); init(getApplicationContext()); }
            catch (Throwable t) { startError = "TLS init: " + t.getMessage(); }
        }
        getWindow().setStatusBarColor(BG);
        getWindow().setNavigationBarColor(SURFACE);

        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(BG);

        // Header: logo, app name, live status.
        LinearLayout header = row();
        header.setPadding(dp(20), dp(16), dp(20), dp(4));
        ImageView logo = new ImageView(this);
        logo.setImageResource(R.drawable.rustsync);
        header.addView(logo, new LinearLayout.LayoutParams(dp(40), dp(40)));
        LinearLayout brand = column();
        brand.setPadding(dp(12), 0, 0, 0);
        brand.addView(text("RustSync", 19, TEXT, true));
        LinearLayout status = row();
        statusDot = new View(this);
        status.addView(statusDot, margins(new LinearLayout.LayoutParams(dp(8), dp(8)), 0, 0, dp(6), 0));
        statusLine = text("", 13, MUTED, false);
        statusLine.setSingleLine(true);
        statusLine.setEllipsize(TextUtils.TruncateAt.END);
        status.addView(statusLine);
        brand.addView(status);
        header.addView(brand, new LinearLayout.LayoutParams(0, -2, 1));
        root.addView(header);

        pageTitle = text("", 28, TEXT, true);
        pageTitle.setPadding(dp(20), dp(14), dp(20), dp(6));
        root.addView(pageTitle);

        scroll = new ScrollView(this);
        scroll.setFillViewport(true);
        scroll.setVerticalScrollBarEnabled(false);
        content = column();
        content.setPadding(dp(16), dp(6), dp(16), dp(24));
        scroll.addView(content);
        root.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1));

        nav = row();
        nav.setBackgroundColor(SURFACE);
        nav.setPadding(dp(6), dp(6), dp(6), dp(6));
        root.addView(nav, new LinearLayout.LayoutParams(-1, -2));
        setContentView(root);
        renderNav();
        render();
    }

    @Override protected void onStart() {
        super.onStart();
        visible = true;
        if (loadError != null) { startError = loadError; render(); return; }
        WifiManager wifi = (WifiManager) getApplicationContext().getSystemService(WIFI_SERVICE);
        if (wifi != null) {
            multicast = wifi.createMulticastLock("RustSync");
            multicast.setReferenceCounted(false);
            try { multicast.acquire(); } catch (RuntimeException ignored) {}
        }
        WORK.execute(() -> {
            try {
                JSONObject result = new JSONObject(start(getFilesDir().getAbsolutePath(), deviceName()));
                if (!result.optBoolean("ok")) throw new IOException(result.optString("error"));
                handler.post(() -> { started = true; startError = null; refresh(); });
            } catch (Throwable e) {
                handler.post(() -> { startError = String.valueOf(e.getMessage()); render(); });
            }
        });
    }

    @Override protected void onStop() {
        visible = false;
        pending = false;
        started = false;
        handler.removeCallbacksAndMessages(null);
        if (multicast != null && multicast.isHeld()) multicast.release();
        if (loadError == null) WORK.execute(() -> { try { stop(); } catch (Throwable ignored) {} });
        super.onStop();
    }

    @Override protected void onSaveInstanceState(Bundle state) {
        state.putString("import", importFolder);
        state.putString("importId", importFolderId);
        state.putString("export", exportFile);
        state.putInt("page", page);
        super.onSaveInstanceState(state);
    }

    private static String deviceName() {
        String model = Build.MODEL == null ? "Android" : Build.MODEL;
        String maker = Build.MANUFACTURER == null ? "" : Build.MANUFACTURER;
        if (!maker.isEmpty() && !model.toLowerCase().startsWith(maker.toLowerCase()))
            model = Character.toUpperCase(maker.charAt(0)) + maker.substring(1) + " " + model;
        return model;
    }

    // ---------------------------------------------------------------- views

    private String tr(String en, String vi) { return vietnamese ? vi : en; }
    private int dp(float value) { return (int)(getResources().getDisplayMetrics().density * value + .5f); }

    private LinearLayout column() {
        LinearLayout view = new LinearLayout(this);
        view.setOrientation(LinearLayout.VERTICAL);
        return view;
    }

    private LinearLayout row() {
        LinearLayout view = new LinearLayout(this);
        view.setOrientation(LinearLayout.HORIZONTAL);
        view.setGravity(Gravity.CENTER_VERTICAL);
        return view;
    }

    private static <T extends LinearLayout.LayoutParams> T margins(T p, int l, int t, int r, int b) {
        p.setMargins(l, t, r, b);
        return p;
    }

    private TextView text(String value, float size, int color, boolean bold) {
        TextView view = new TextView(this);
        view.setText(value);
        view.setTextSize(size);
        view.setTextColor(color);
        view.setTypeface(Typeface.create("sans-serif" + (bold ? "-medium" : ""), Typeface.NORMAL));
        view.setLineSpacing(0, 1.1f);
        return view;
    }

    private GradientDrawable shape(int fill, float radius, int stroke) {
        GradientDrawable d = new GradientDrawable();
        d.setColor(fill);
        d.setCornerRadius(dp(radius));
        if (stroke != 0) d.setStroke(dp(1), stroke);
        return d;
    }

    private void dot(View view, int color) {
        GradientDrawable d = new GradientDrawable();
        d.setShape(GradientDrawable.OVAL);
        d.setColor(color);
        view.setBackground(d);
    }

    /** A rounded surface card appended to the page. */
    private LinearLayout card() {
        LinearLayout view = column();
        view.setPadding(dp(16), dp(16), dp(16), dp(16));
        view.setBackground(shape(SURFACE, 18, BORDER));
        content.addView(view, margins(new LinearLayout.LayoutParams(-1, -2), 0, 0, 0, dp(12)));
        return view;
    }

    private LinearLayout card(String title, String description) {
        LinearLayout view = card();
        view.addView(text(title, 17, TEXT, true));
        if (description != null && !description.isEmpty()) {
            TextView d = text(description, 14, MUTED, false);
            d.setPadding(0, dp(4), 0, 0);
            view.addView(d);
        }
        return view;
    }

    private void section(String label) {
        TextView t = text(label.toUpperCase(), 12, MUTED, true);
        t.setLetterSpacing(0.08f);
        t.setPadding(dp(4), dp(10), 0, dp(8));
        content.addView(t);
    }

    private TextView pill(String label, int color) {
        TextView t = text(label, 12, color, true);
        t.setPadding(dp(10), dp(3), dp(10), dp(4));
        t.setBackground(shape(Color.argb(40, Color.red(color), Color.green(color), Color.blue(color)), 20, 0));
        return t;
    }

    private static final int PRIMARY = 0, SECONDARY = 1, DANGER = 2;

    private TextView button(String label, int kind, Runnable action) {
        TextView b = text(label, 14, kind == PRIMARY ? Color.WHITE : kind == DANGER ? RED : TEXT, true);
        b.setGravity(Gravity.CENTER);
        b.setPadding(dp(16), dp(10), dp(16), dp(11));
        b.setMinHeight(dp(42));
        GradientDrawable fill;
        if (kind == PRIMARY) {
            fill = new GradientDrawable(GradientDrawable.Orientation.LEFT_RIGHT, new int[]{ACCENT, Color.rgb(56, 189, 248)});
            fill.setCornerRadius(dp(12));
        } else fill = shape(RAISED, 12, kind == DANGER ? Color.argb(90, 248, 113, 113) : 0);
        b.setBackground(new RippleDrawable(ColorStateList.valueOf(Color.argb(60, 255, 255, 255)), fill, null));
        b.setOnClickListener(v -> action.run());
        return b;
    }

    /** A wrapping row of buttons inside a card. */
    private LinearLayout actions(LinearLayout parent) {
        HorizontalScrollView hs = new HorizontalScrollView(this);
        hs.setHorizontalScrollBarEnabled(false);
        LinearLayout r = row();
        hs.addView(r);
        parent.addView(hs, margins(new LinearLayout.LayoutParams(-1, -2), 0, dp(14), 0, 0));
        return r;
    }

    private void add(LinearLayout actions, TextView button) {
        actions.addView(button, margins(new LinearLayout.LayoutParams(-2, -2), 0, 0, dp(8), 0));
    }

    private void empty(String title, String hint, String action, Runnable run) {
        LinearLayout c = card();
        c.setGravity(Gravity.CENTER_HORIZONTAL);
        c.setPadding(dp(20), dp(28), dp(20), dp(24));
        ImageView icon = new ImageView(this);
        icon.setImageResource(icons[page]);
        icon.setImageTintList(ColorStateList.valueOf(ACCENT));
        icon.setPadding(dp(12), dp(12), dp(12), dp(12));
        icon.setBackground(shape(Color.argb(36, 79, 140, 255), 18, 0));
        c.addView(icon, new LinearLayout.LayoutParams(dp(56), dp(56)));
        TextView t = text(title, 17, TEXT, true);
        t.setGravity(Gravity.CENTER);
        t.setPadding(0, dp(14), 0, dp(4));
        c.addView(t);
        TextView h = text(hint, 14, MUTED, false);
        h.setGravity(Gravity.CENTER);
        c.addView(h);
        if (action != null) {
            TextView b = button(action, PRIMARY, run);
            c.addView(b, margins(new LinearLayout.LayoutParams(-2, -2), 0, dp(16), 0, 0));
        }
    }

    // ------------------------------------------------------------ commands

    private JSONObject call(String cmd, String... args) throws Exception {
        JSONObject command = new JSONObject().put("cmd", cmd);
        for (int i = 0; i < args.length; i += 2) command.put(args[i], args[i + 1]);
        return send(command);
    }

    private JSONObject send(JSONObject command) throws Exception {
        String reply = request(command.toString());
        if (reply == null) throw new IOException("No reply");
        JSONObject result = new JSONObject(reply);
        if (!result.optBoolean("ok")) throw new IOException(result.optString("error"));
        return result;
    }

    private void command(String cmd, String... args) {
        WORK.execute(() -> {
            try { call(cmd, args); handler.post(this::refresh); }
            catch (Throwable e) { report(e); }
        });
    }

    private void flag(String cmd, String idKey, String id, String field, boolean value, String device) {
        WORK.execute(() -> {
            try {
                JSONObject data = new JSONObject().put("cmd", cmd).put(idKey, id).put(field, value);
                if (device != null) data.put("device", device);
                send(data);
                handler.post(this::refresh);
            } catch (Throwable e) { report(e); }
        });
    }

    private void report(Throwable error) {
        handler.post(() -> { if (visible) Toast.makeText(this, String.valueOf(error.getMessage()), Toast.LENGTH_LONG).show(); });
    }

    private void refresh() {
        if (!visible || pending || !started) return;
        pending = true;
        WORK.execute(() -> {
            JSONObject updated = null;
            try { updated = call("snapshot").optJSONObject("result"); } catch (Throwable ignored) {}
            JSONObject response = updated;
            handler.post(() -> {
                pending = false;
                if (!visible) return;
                if (response != null && !response.toString().equals(snapshot.toString())) {
                    snapshot = response;
                    JSONObject settings = snapshot.optJSONObject("settings");
                    if (settings != null && settings.has("lang")) {
                        boolean next = settings.optString("lang").equals("vi");
                        if (vietnamese != next) { vietnamese = next; renderNav(); }
                    }
                    if (page != 3 && page != 4) render(); else updateHeader();
                }
                handler.removeCallbacks(tick);
                handler.postDelayed(tick, 1500);
            });
        });
    }
    private final Runnable tick = this::refresh;

    private JSONArray array(String name) {
        JSONArray a = snapshot.optJSONArray(name);
        return a == null ? new JSONArray() : a;
    }

    // ---------------------------------------------------------- navigation

    private final int[] icons = {R.drawable.ic_folder, R.drawable.ic_devices, R.drawable.ic_activity, R.drawable.ic_restore, R.drawable.ic_settings};

    private String[] labels() {
        return new String[]{tr("Folders", "Thư mục"), tr("Devices", "Thiết bị"), tr("Activity", "Hoạt động"),
            tr("Restore", "Khôi phục"), tr("Settings", "Cài đặt")};
    }

    private void renderNav() {
        nav.removeAllViews();
        String[] labels = labels();
        for (int i = 0; i < labels.length; i++) {
            final int target = i;
            boolean on = page == i;
            LinearLayout item = column();
            item.setGravity(Gravity.CENTER);
            item.setPadding(0, dp(6), 0, dp(6));
            ImageView icon = new ImageView(this);
            icon.setImageResource(icons[i]);
            icon.setImageTintList(ColorStateList.valueOf(on ? ACCENT : MUTED));
            FrameLayout iconWrap = new FrameLayout(this);
            iconWrap.setPadding(dp(16), dp(4), dp(16), dp(4));
            if (on) iconWrap.setBackground(shape(Color.argb(46, 79, 140, 255), 16, 0));
            iconWrap.addView(icon, new FrameLayout.LayoutParams(dp(22), dp(22)));
            item.addView(iconWrap);
            TextView label = text(labels[i], 11, on ? TEXT : MUTED, on);
            label.setSingleLine(true);
            label.setPadding(0, dp(4), 0, 0);
            item.addView(label);
            item.setBackground(new RippleDrawable(ColorStateList.valueOf(Color.argb(40, 255, 255, 255)), null, shape(Color.WHITE, 14, 0)));
            item.setOnClickListener(v -> {
                if (page == target) { scroll.smoothScrollTo(0, 0); return; }
                page = target;
                renderNav();
                render();
                scroll.scrollTo(0, 0);
            });
            nav.addView(item, new LinearLayout.LayoutParams(0, -2, 1));
        }
    }

    private void updateHeader() {
        pageTitle.setText(labels()[page]);
        int color; String line;
        if (startError != null) { color = RED; line = tr("Could not start", "Không khởi động được"); }
        else if (!started) { color = AMBER; line = tr("Starting…", "Đang khởi động…"); }
        else {
            String overall = snapshot.optString("overall");
            String name = snapshot.optString("device_name");
            switch (overall) {
                case "Syncing": color = ACCENT; line = tr("Syncing", "Đang đồng bộ"); break;
                case "Paused": color = AMBER; line = tr("Paused", "Tạm dừng"); break;
                case "Error": color = RED; line = tr("Needs attention", "Cần kiểm tra"); break;
                default: color = GREEN; line = tr("Up to date", "Đã đồng bộ");
            }
            if (!snapshot.optBoolean("online", true)) { color = MUTED; line = tr("Offline", "Ngoại tuyến"); }
            if (!name.isEmpty()) line += "  ·  " + name;
        }
        dot(statusDot, color);
        statusLine.setText(line);
    }

    private void render() {
        int y = scroll.getScrollY();
        content.removeAllViews();
        updateHeader();
        if (startError != null) {
            LinearLayout c = card(tr("RustSync could not start", "RustSync không khởi động được"), startError);
            add(actions(c), button(tr("Try again", "Thử lại"), PRIMARY, this::recreate));
        } else switch (page) {
            case 0: folders(); break;
            case 1: devices(); break;
            case 2: activity(); break;
            case 3: restorePage(); break;
            default: settings();
        }
        if (y != 0) scroll.post(() -> scroll.scrollTo(0, y));
    }

    // --------------------------------------------------------------- pages

    private void stat(LinearLayout parent, String value, String label, int color) {
        LinearLayout box = column();
        box.setPadding(dp(14), dp(12), dp(14), dp(12));
        box.setBackground(shape(SURFACE, 16, BORDER));
        box.addView(text(value, 24, color, true));
        box.addView(text(label, 12, MUTED, false));
        parent.addView(box, margins(new LinearLayout.LayoutParams(0, -2, 1), 0, 0, dp(parent.getChildCount() < 2 ? 8 : 0), 0));
    }

    private void newFolder() {
        input(tr("Folder name", "Tên thư mục"), "", label -> {
            File folder = new File(filesRoot, java.util.UUID.randomUUID().toString());
            command("add_folder", "path", folder.getAbsolutePath(), "label", label);
        });
    }

    private void folders() {
        JSONArray folders = array("folders"), offers = array("offers"), devices = array("devices");
        int online = 0;
        for (int i = 0; i < devices.length(); i++) if (devices.optJSONObject(i).optBoolean("online")) online++;
        LinearLayout stats = row();
        content.addView(stats, margins(new LinearLayout.LayoutParams(-1, -2), 0, 0, 0, dp(12)));
        stat(stats, String.valueOf(folders.length()), tr("Folders", "Thư mục"), TEXT);
        stat(stats, String.valueOf(online), tr("Online", "Trực tuyến"), online > 0 ? GREEN : TEXT);
        stat(stats, String.valueOf(offers.length()), tr("Invites", "Lời mời"), offers.length() > 0 ? AMBER : TEXT);

        for (int i = 0; i < offers.length(); i++) {
            JSONObject offer = offers.optJSONObject(i);
            String folder = offer.optString("folder_id"), peer = offer.optString("device_id");
            LinearLayout item = card(offer.optString("label"),
                tr("Shared by ", "Được chia sẻ từ ") + offer.optString("device_name"));
            LinearLayout a = actions(item);
            add(a, button(tr("Accept", "Nhận"), PRIMARY, () -> command("accept_offer", "folder", folder, "device", peer,
                "path", filesRoot.getAbsolutePath())));
            add(a, button(tr("Dismiss", "Bỏ qua"), SECONDARY, () -> command("ignore_offer", "folder", folder, "device", peer)));
        }

        if (folders.length() == 0) {
            empty(tr("No folders yet", "Chưa có thư mục"),
                tr("Create a folder and import files, or accept a share from another device.",
                    "Tạo thư mục rồi nhập tệp, hoặc nhận chia sẻ từ thiết bị khác."),
                tr("New folder", "Thư mục mới"), this::newFolder);
            return;
        }
        section(tr("Synced folders", "Thư mục đồng bộ"));
        for (int i = 0; i < folders.length(); i++) {
            JSONObject f = folders.optJSONObject(i);
            String id = f.optString("id"), path = f.optString("path");
            JSONObject state = f.optJSONObject("state");
            String kind = state == null ? "" : state.optString("kind");
            LinearLayout item = card();
            LinearLayout head = row();
            TextView name = text(f.optString("label"), 17, TEXT, true);
            name.setSingleLine(true);
            name.setEllipsize(TextUtils.TruncateAt.END);
            head.addView(name, new LinearLayout.LayoutParams(0, -2, 1));
            head.addView(pill(status(kind, state), statusColor(kind)));
            item.addView(head);
            JSONArray shared = f.optJSONArray("devices");
            int peers = shared == null ? 0 : shared.length();
            TextView meta = text(f.optLong("files") + tr(" files", " tệp") + "  ·  " + size(f.optLong("bytes"))
                + "  ·  " + (peers == 0 ? tr("not shared", "chưa chia sẻ") : peers + tr(" device(s)", " thiết bị")), 13, MUTED, false);
            meta.setPadding(0, dp(6), 0, 0);
            item.addView(meta);
            long need = f.optLong("need_bytes"), done = f.optLong("done_bytes");
            if (kind.equals("Syncing") && need > 0) item.addView(progress((float) done / Math.max(1, need)));
            String error = kind.equals("Error") ? state.optString("detail") : "";
            if (!error.isEmpty()) {
                item.addView(text(error.equals(MISSING_MARKER)
                    ? tr("The folder marker is missing. Sync is stopped until it is repaired.",
                         "Thiếu dấu nhận diện thư mục. Đồng bộ đã dừng cho đến khi sửa xong.")
                    : error, 13, AMBER, false));
            }

            LinearLayout a = actions(item);
            add(a, button(tr("Import", "Nhập tệp"), PRIMARY, () -> {
                importFolder = path;
                importFolderId = id;
                Intent picker = new Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*").addCategory(Intent.CATEGORY_OPENABLE);
                startActivityForResult(picker, IMPORT);
            }));
            add(a, button(tr("Export", "Xuất tệp"), SECONDARY, () -> selectExport(new File(path))));
            add(a, button(tr("Share", "Chia sẻ"), SECONDARY, () -> share(id, shared)));
            add(a, button("•••", SECONDARY, () -> folderMenu(f, id, kind)));
            if (error.equals(MISSING_MARKER)) add(a, button(tr("Repair marker", "Sửa dấu nhận diện"), SECONDARY,
                () -> command("repair_folder_marker", "folder", id)));
            if (kind.equals("NeedsConfirm")) add(a, button(tr("Review deletions", "Duyệt xóa"), DANGER,
                () -> confirm(tr("Move synced deletions to the restore bin?", "Chuyển tệp bị xóa tới thùng khôi phục?"),
                    () -> command("allow_deletions", "folder", id))));
        }
        LinearLayout add = row();
        add.setGravity(Gravity.CENTER);
        add.addView(button("+  " + tr("New folder", "Thư mục mới"), SECONDARY, this::newFolder));
        content.addView(add);
    }

    private View progress(float fraction) {
        FrameLayout bar = new FrameLayout(this);
        bar.setBackground(shape(RAISED, 4, 0));
        View fill = new View(this);
        fill.setBackground(shape(ACCENT, 4, 0));
        bar.addView(fill, new FrameLayout.LayoutParams(0, -1));
        bar.post(() -> {
            fill.getLayoutParams().width = (int) (bar.getWidth() * Math.min(1f, Math.max(0f, fraction)));
            fill.requestLayout();
        });
        bar.setLayoutParams(margins(new LinearLayout.LayoutParams(-1, dp(6)), 0, dp(10), 0, 0));
        return bar;
    }

    private void folderMenu(JSONObject f, String id, String kind) {
        boolean paused = kind.equals("Paused");
        JSONArray errors = f.optJSONArray("errors");
        boolean hasErrors = errors != null && errors.length() > 0;
        java.util.List<String> items = new java.util.ArrayList<>();
        items.add(paused ? tr("Resume syncing", "Tiếp tục đồng bộ") : tr("Pause syncing", "Tạm dừng đồng bộ"));
        if (hasErrors) items.add(tr("View sync errors", "Xem lỗi đồng bộ"));
        items.add(tr("Stop syncing this folder", "Bỏ đồng bộ thư mục này"));
        dialog().setTitle(f.optString("label")).setItems(items.toArray(new String[0]), (d, n) -> {
            String choice = items.get(n);
            if (n == 0) flag("pause_folder", "folder", id, "paused", !paused, null);
            else if (hasErrors && n == 1) {
                StringBuilder details = new StringBuilder();
                for (int k = 0; k < Math.min(12, errors.length()); k++) {
                    JSONObject e = errors.optJSONObject(k);
                    details.append(e.optString("path")).append(" — ").append(e.optString("error")).append("\n\n");
                }
                dialog().setTitle(choice).setMessage(details.toString().trim()).setPositiveButton(android.R.string.ok, null).show();
            } else confirm(tr("Stop syncing? Files already exported stay on your phone.", "Ngừng đồng bộ? Tệp đã xuất vẫn được giữ trên điện thoại."),
                () -> command("remove_folder", "folder", id));
        }).show();
    }

    private int statusColor(String kind) {
        switch (kind) {
            case "UpToDate": return GREEN;
            case "Syncing": case "Scanning": return ACCENT;
            case "Paused": case "Waiting": case "NeedsConfirm": return AMBER;
            case "Error": return RED;
            default: return MUTED;
        }
    }

    private String status(String kind, JSONObject state) {
        switch (kind) {
            case "UpToDate": return tr("Up to date", "Đã đồng bộ");
            case "Waiting": return tr("Waiting", "Đang chờ");
            case "Paused": return tr("Paused", "Tạm dừng");
            case "Scanning": return tr("Scanning", "Đang quét");
            case "Syncing": return tr("Syncing", "Đang đồng bộ");
            case "NeedsConfirm": return state.optLong("detail") + tr(" to review", " cần duyệt");
            case "Error": return tr("Error", "Lỗi");
            default: return "—";
        }
    }

    private static String size(long bytes) {
        if (bytes < 1024) return bytes + " B";
        String[] u = {"KB", "MB", "GB", "TB"};
        double v = bytes; int i = -1;
        do { v /= 1024; i++; } while (v >= 1024 && i < u.length - 1);
        return String.format(java.util.Locale.ROOT, v < 10 ? "%.1f %s" : "%.0f %s", v, u[i]);
    }

    private void share(String folder, JSONArray current) {
        JSONArray peers = array("devices");
        if (peers.length() == 0) {
            Toast.makeText(this, tr("Pair a device first.", "Hãy ghép đôi thiết bị trước."), Toast.LENGTH_SHORT).show();
            page = 1; renderNav(); render();
            return;
        }
        String[] names = new String[peers.length()];
        boolean[] active = new boolean[names.length];
        for (int i = 0; i < names.length; i++) {
            JSONObject device = peers.optJSONObject(i);
            if (current != null)
                for (int j = 0; j < current.length(); j++) active[i] |= current.optString(j).equals(device.optString("id"));
            names[i] = (active[i] ? "✓  " : "     ") + device.optString("name");
        }
        dialog().setTitle(tr("Share with", "Chia sẻ với")).setItems(names, (d, n) ->
            flag("share_folder", "folder", folder, "share", !active[n], peers.optJSONObject(n).optString("id"))).show();
    }

    private void devices() {
        JSONObject pairing = snapshot.optJSONObject("pairing");
        String state = pairing == null ? "Idle" : pairing.optString("state");
        JSONObject detail = pairing == null ? null : pairing.optJSONObject("detail");
        String code = detail == null ? "" : detail.optString("code");

        LinearLayout pair = card(tr("Pair a device", "Ghép đôi thiết bị"),
            tr("Create a code on one device and enter it on the other. Codes work once.",
                "Tạo mã trên một thiết bị rồi nhập trên thiết bị kia. Mỗi mã chỉ dùng một lần."));
        if (!code.isEmpty()) {
            TextView c = text(code, 24, ACCENT2, true);
            c.setTypeface(Typeface.MONOSPACE, Typeface.BOLD);
            c.setGravity(Gravity.CENTER);
            c.setPadding(dp(12), dp(16), dp(12), dp(16));
            c.setBackground(shape(RAISED, 14, 0));
            c.setTextIsSelectable(true);
            pair.addView(c, margins(new LinearLayout.LayoutParams(-1, -2), 0, dp(14), 0, 0));
            TextView wait = text(tr("Waiting for the other device…", "Đang chờ thiết bị kia…"), 13, MUTED, false);
            wait.setGravity(Gravity.CENTER);
            wait.setPadding(0, dp(8), 0, 0);
            pair.addView(wait);
        } else if (state.equals("Joining")) {
            pair.addView(pill(tr("Connecting…", "Đang kết nối…"), ACCENT), margins(new LinearLayout.LayoutParams(-2, -2), 0, dp(12), 0, 0));
        } else if (state.equals("Failed")) {
            pair.addView(pill(pairing.optString("detail"), RED), margins(new LinearLayout.LayoutParams(-2, -2), 0, dp(12), 0, 0));
        } else if (state.equals("Done") && detail != null) {
            pair.addView(pill(tr("Paired with ", "Đã ghép đôi với ") + detail.optString("device"), GREEN),
                margins(new LinearLayout.LayoutParams(-2, -2), 0, dp(12), 0, 0));
        }
        LinearLayout a = actions(pair);
        if (!code.isEmpty()) {
            add(a, button(tr("Copy code", "Sao chép mã"), PRIMARY, () -> {
                ((ClipboardManager) getSystemService(CLIPBOARD_SERVICE)).setPrimaryClip(ClipData.newPlainText("RustSync", code));
                Toast.makeText(this, tr("Copied", "Đã sao chép"), Toast.LENGTH_SHORT).show();
            }));
            add(a, button(tr("Cancel", "Hủy"), SECONDARY, () -> command("cancel_pairing")));
        } else {
            add(a, button(tr("Enter code", "Nhập mã"), PRIMARY,
                () -> input(tr("Pairing code", "Mã ghép đôi"), "7-river-tiger-ocean", value -> command("join_pairing", "code", value))));
            add(a, button(tr("Create code", "Tạo mã"), SECONDARY, () -> command("start_pairing")));
        }

        JSONArray peers = array("devices");
        if (peers.length() == 0) return;
        section(tr("Paired devices", "Thiết bị đã ghép đôi"));
        for (int i = 0; i < peers.length(); i++) {
            JSONObject peer = peers.optJSONObject(i);
            boolean on = peer.optBoolean("online");
            LinearLayout item = card();
            LinearLayout head = row();
            View d = new View(this);
            dot(d, on ? GREEN : MUTED);
            head.addView(d, margins(new LinearLayout.LayoutParams(dp(10), dp(10)), 0, 0, dp(10), 0));
            TextView name = text(peer.optString("name"), 16, TEXT, true);
            name.setSingleLine(true);
            name.setEllipsize(TextUtils.TruncateAt.END);
            head.addView(name, new LinearLayout.LayoutParams(0, -2, 1));
            TextView forget = text(tr("Forget", "Quên"), 13, RED, true);
            forget.setPadding(dp(10), dp(6), 0, dp(6));
            forget.setOnClickListener(v -> confirm(tr("Forget this device?", "Quên thiết bị này?"),
                () -> command("remove_device", "device", peer.optString("id"))));
            head.addView(forget);
            item.addView(head);
            String link = on ? peer.optString("link") + (peer.optInt("rtt_ms") > 0 ? "  ·  " + peer.optInt("rtt_ms") + " ms" : "")
                : tr("Offline", "Ngoại tuyến");
            TextView meta = text(peer.optString("short") + "  ·  " + link, 13, MUTED, false);
            meta.setPadding(dp(20), dp(4), 0, 0);
            item.addView(meta);
        }
    }

    private void activity() {
        JSONArray events = array("events");
        if (events.length() == 0) {
            empty(tr("No activity yet", "Chưa có hoạt động"),
                tr("Transfers, conflicts and connections will appear here.", "Tệp đã đồng bộ, xung đột và kết nối sẽ hiện ở đây."), null, null);
            return;
        }
        LinearLayout list = card();
        list.setPadding(dp(16), dp(6), dp(16), dp(6));
        DateFormat time = DateFormat.getTimeInstance(DateFormat.SHORT);
        for (int i = 0; i < events.length(); i++) {
            JSONObject e = events.optJSONObject(i);
            String kind = e.optString("kind");
            LinearLayout r = row();
            r.setPadding(0, dp(10), 0, dp(10));
            View d = new View(this);
            dot(d, kind.equals("Error") || kind.equals("Conflict") ? RED : kind.equals("Deleted") ? AMBER
                : kind.equals("Connected") || kind.equals("Paired") ? GREEN : ACCENT);
            r.addView(d, margins(new LinearLayout.LayoutParams(dp(8), dp(8)), 0, 0, dp(12), 0));
            LinearLayout body = column();
            String path = e.optString("path");
            TextView title = text(eventLabel(kind) + (path.isEmpty() ? "" : "  " + path), 14, TEXT, false);
            title.setSingleLine(true);
            title.setEllipsize(TextUtils.TruncateAt.MIDDLE);
            body.addView(title);
            String sub = e.optString("folder");
            if (!e.optString("device").isEmpty()) sub += (sub.isEmpty() ? "" : "  ·  ") + e.optString("device");
            if (!e.optString("detail").isEmpty()) sub += (sub.isEmpty() ? "" : "  ·  ") + e.optString("detail");
            TextView s = text(sub, 12, MUTED, false);
            s.setSingleLine(true);
            s.setEllipsize(TextUtils.TruncateAt.END);
            body.addView(s);
            r.addView(body, new LinearLayout.LayoutParams(0, -2, 1));
            long t = e.optLong("time");
            if (t > 0) r.addView(text(time.format(new Date(t < 100_000_000_000L ? t * 1000 : t)), 12, MUTED, false));
            list.addView(r);
            if (i + 1 < events.length()) {
                View line = new View(this);
                line.setBackgroundColor(BORDER);
                list.addView(line, new LinearLayout.LayoutParams(-1, 1));
            }
        }
    }

    private String eventLabel(String kind) {
        switch (kind) {
            case "Added": return tr("Added", "Đã thêm");
            case "Updated": return tr("Updated", "Đã cập nhật");
            case "Deleted": return tr("Deleted", "Đã xóa");
            case "Conflict": return tr("Conflict", "Xung đột");
            case "Error": return tr("Error", "Lỗi");
            case "Connected": return tr("Connected", "Đã kết nối");
            case "Disconnected": return tr("Disconnected", "Mất kết nối");
            case "Paired": return tr("Paired", "Đã ghép đôi");
            default: return kind;
        }
    }

    private void restorePage() {
        TextView loading = text(tr("Loading…", "Đang tải…"), 14, MUTED, false);
        loading.setPadding(dp(4), dp(8), 0, 0);
        content.addView(loading);
        if (!started) return;
        WORK.execute(() -> {
            JSONArray entries;
            try { entries = call("trash").optJSONArray("result"); }
            catch (Throwable e) { report(e); return; }
            handler.post(() -> {
                if (!visible || page != 3) return;
                content.removeAllViews();
                if (entries == null || entries.length() == 0) {
                    empty(tr("Restore bin is empty", "Thùng khôi phục trống"),
                        tr("Files deleted or replaced by sync are kept here for 30 days.",
                            "Tệp bị xóa hoặc bị ghi đè khi đồng bộ được giữ ở đây 30 ngày."), null, null);
                    return;
                }
                section(tr("Kept for 30 days", "Giữ trong 30 ngày"));
                for (int i = 0; i < entries.length(); i++) {
                    JSONObject item = entries.optJSONObject(i);
                    LinearLayout c = card();
                    LinearLayout head = row();
                    LinearLayout body = column();
                    TextView name = text(item.optString("path"), 15, TEXT, true);
                    name.setSingleLine(true);
                    name.setEllipsize(TextUtils.TruncateAt.MIDDLE);
                    body.addView(name);
                    body.addView(text(item.optString("folder") + "  ·  " + item.optString("day")
                        + (item.optBoolean("is_dir") ? "" : "  ·  " + size(item.optLong("size"))), 12, MUTED, false));
                    head.addView(body, new LinearLayout.LayoutParams(0, -2, 1));
                    head.addView(button(tr("Restore", "Khôi phục"), SECONDARY, () -> {
                        command("restore", "folder", item.optString("folder_id"), "day", item.optString("day"), "path", item.optString("path"));
                        c.animate().alpha(0f).setDuration(200).withEndAction(() -> content.removeView(c)).start();
                    }), margins(new LinearLayout.LayoutParams(-2, -2), dp(10), 0, 0, 0));
                    c.addView(head);
                }
            });
        });
    }

    private void settings() {
        LinearLayout lang = card(tr("Language", "Ngôn ngữ"), null);
        LinearLayout seg = row();
        seg.setBackground(shape(RAISED, 12, 0));
        seg.setPadding(dp(4), dp(4), dp(4), dp(4));
        for (String[] option : new String[][]{{"en", "English"}, {"vi", "Tiếng Việt"}}) {
            boolean on = vietnamese == option[0].equals("vi");
            TextView t = text(option[1], 14, on ? Color.WHITE : MUTED, true);
            t.setGravity(Gravity.CENTER);
            t.setPadding(0, dp(9), 0, dp(10));
            if (on) t.setBackground(shape(ACCENT, 9, 0));
            t.setOnClickListener(v -> language(option[0]));
            seg.addView(t, new LinearLayout.LayoutParams(0, -2, 1));
        }
        lang.addView(seg, margins(new LinearLayout.LayoutParams(-1, -2), 0, dp(12), 0, 0));

        LinearLayout device = card(tr("This device", "Thiết bị này"), snapshot.optString("device_name", deviceName())
            + (snapshot.optString("device_short").isEmpty() ? "" : "  ·  " + snapshot.optString("device_short")));
        add(actions(device), button(tr("Rename", "Đổi tên"), SECONDARY, () -> input(tr("Device name", "Tên thiết bị"),
            snapshot.optString("device_name"), value -> command("set_device_name", "name", value))));

        card(tr("Background sync", "Đồng bộ nền"), tr("On Android, RustSync syncs while the app is open. Use Export to keep a copy in your phone's storage.",
            "Trên Android, RustSync đồng bộ khi app đang mở. Dùng Xuất tệp để lưu bản sao vào bộ nhớ điện thoại."));

        LinearLayout about = card("RustSync " + snapshot.optString("version", ""),
            tr("Private, peer-to-peer file sync. End-to-end encrypted, no cloud.", "Đồng bộ tệp riêng tư, ngang hàng. Mã hóa đầu cuối, không qua cloud."));
        add(actions(about), button(tr("Check for updates", "Kiểm tra cập nhật"), SECONDARY, () -> startActivity(
            new Intent(Intent.ACTION_VIEW, Uri.parse("https://github.com/tuancris/rustsync/releases/latest")))));
    }

    private void language(String value) {
        vietnamese = value.equals("vi");
        command("set_setting", "key", "lang", "value", value);
        renderNav();
        render();
    }

    // ------------------------------------------------------------- dialogs

    private AlertDialog.Builder dialog() {
        return new AlertDialog.Builder(this, android.R.style.Theme_Material_Dialog_Alert);
    }

    private void input(String title, String hint, java.util.function.Consumer<String> next) {
        EditText field = new EditText(this);
        field.setSingleLine(true);
        field.setHint(hint);
        FrameLayout wrap = new FrameLayout(this);
        wrap.setPadding(dp(20), dp(8), dp(20), 0);
        wrap.addView(field);
        AlertDialog d = dialog().setTitle(title).setView(wrap)
            .setNegativeButton(android.R.string.cancel, null).setPositiveButton(android.R.string.ok, (x, n) -> {
                String value = field.getText().toString().trim();
                if (!value.isEmpty()) next.accept(value);
            }).create();
        d.setOnShowListener(x -> field.requestFocus());
        d.show();
    }

    private void confirm(String title, Runnable action) {
        dialog().setTitle(title).setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton(android.R.string.ok, (d, n) -> action.run()).show();
    }

    private void selectExport(File folder) {
        File[] listed = folder.listFiles(f -> !f.getName().equalsIgnoreCase(".rustsync"));
        if (listed == null || listed.length == 0) {
            Toast.makeText(this, tr("This folder is empty.", "Thư mục đang trống."), Toast.LENGTH_SHORT).show();
            return;
        }
        java.util.Arrays.sort(listed, java.util.Comparator.comparing(File::getName, String.CASE_INSENSITIVE_ORDER));
        String[] names = java.util.Arrays.stream(listed).map(f -> (f.isDirectory() ? "📁  " : "") + f.getName()).toArray(String[]::new);
        dialog().setTitle(folder.getParentFile() != null && folder.getParentFile().equals(filesRoot) ? tr("Choose a file", "Chọn tệp") : folder.getName())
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
        String folderId = importFolderId;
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
                    File dir = new File(path);
                    File metadata = new File(dir, ".rustsync");
                    File marker = new File(metadata, "folder-id");
                    if (folderId == null || !marker.isFile() ||
                        !folderId.equals(new String(Files.readAllBytes(marker.toPath()), java.nio.charset.StandardCharsets.UTF_8).trim())) {
                        throw new IOException(tr("Sync folder is unavailable. Check its status and try again.",
                            "Thư mục đồng bộ chưa sẵn sàng. Kiểm tra trạng thái rồi thử lại."));
                    }
                    File dest = new File(dir, name);
                    File staging = new File(metadata, "import");
                    if (!staging.mkdir() && !staging.isDirectory()) throw new IOException("Could not create an import staging directory");
                    File partial = File.createTempFile("import-", ".tmp", staging);
                    try {
                        try (InputStream in = getContentResolver().openInputStream(uri); OutputStream out = Files.newOutputStream(partial.toPath())) {
                            if (in == null) throw new IOException("Could not open the selected file");
                            transfer(in, out);
                        }
                        Files.move(partial.toPath(), dest.toPath());
                    } finally { partial.delete(); }
                    handler.post(() -> Toast.makeText(this, tr("Imported ", "Đã nhập ") + dest.getName(), Toast.LENGTH_SHORT).show());
                } else {
                    try (InputStream in = Files.newInputStream(new File(path).toPath()); OutputStream out = getContentResolver().openOutputStream(uri)) {
                        if (out == null) throw new IOException("Could not write the selected file");
                        transfer(in, out);
                    }
                    handler.post(() -> Toast.makeText(this, tr("Exported", "Đã xuất tệp"), Toast.LENGTH_SHORT).show());
                }
                handler.post(this::refresh);
            } catch (Throwable e) { report(e); }
        });
    }

    private static void transfer(InputStream in, OutputStream out) throws IOException {
        byte[] buffer = new byte[128 * 1024];
        for (int read; (read = in.read(buffer)) != -1; ) out.write(buffer, 0, read);
    }
}
