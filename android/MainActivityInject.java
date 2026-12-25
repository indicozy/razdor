// Razdor's inject into miniquad's MainActivity (cargo-quad-apk reads quad.toml at the repo
// root). miniquad's onKey returns true for every key, so the system never saw the volume keys
// and the phone's volume did not change. The activity takes the volume keys itself, changes the
// media volume, and passes every other key on.
//
// The keyboard does not squash the game: on API 30+ miniquad pads its layout by the keyboard's
// inset, so the game's surface shrinks into the top part while the keyboard shows. The section
// below pads by the system bars only, so the keyboard floats over the full-size picture, and the
// game draws the text being typed in a strip at the top (src/ui/widgets.rs).

//% IMPORTS

import android.app.ActivityManager;
import android.app.PendingIntent;
import android.content.Intent;
import android.database.Cursor;
import android.os.ParcelFileDescriptor;
import android.net.Uri;
import android.provider.OpenableColumns;
import android.view.Display;
import android.view.DisplayCutout;
import android.content.BroadcastReceiver;
import android.content.IntentFilter;
import android.content.pm.PackageInstaller;
import android.media.AudioManager;
import android.os.BatteryManager;
import android.os.Debug;
import android.os.PowerManager;
import android.view.KeyEvent;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.widget.Toast;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;

//% END

//% MAIN_ACTIVITY_BODY

// The Rust side of the session slot (src/ui/android.rs): written when the activity pauses
// (MAIN_ACTIVITY_ON_PAUSE below). Runs on the activity's UI thread; no game work is done here.
private static native void razdorOnPause();

// The Rust side of the crash report's lifecycle line (src/ui/android.rs, razdorLifecycle). The codes
// are the order of `Life` in src/telemetry/native.rs: 0 pause, 1 resume, 2 surface created,
// 3 surface changed, 4 surface destroyed. Called only through razdorNoteLifecycle: a build whose
// library lacks the export (UnsatisfiedLinkError) must not crash the app; the line is then missing.
private static native void razdorLifecycle(int kind);

private static void razdorNoteLifecycle(int kind) {
    try {
        razdorLifecycle(kind);
    } catch (UnsatisfiedLinkError e) {
        // Not fatal: the report's lifecycle line stays empty.
    }
}

// The surface's created, changed and destroyed events, for the lifecycle line on every API level.
// Separate from razdorWatchSurfaceFrameRate (which votes the frame rate). Never fatal.
private void razdorWatchSurfaceLifecycle() {
    try {
        view.getHolder().addCallback(new SurfaceHolder.Callback() {
            @Override
            public void surfaceCreated(SurfaceHolder holder) {
                razdorNoteLifecycle(2);
            }

            @Override
            public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
                razdorNoteLifecycle(3);
            }

            @Override
            public void surfaceDestroyed(SurfaceHolder holder) {
                razdorNoteLifecycle(4);
            }
        });
    } catch (Throwable t) {
        // Not fatal: the lifecycle line lacks the surface events.
    }
}

// Android 16 (API 36) and newer: the system no longer sends KEYCODE_BACK to the view for an app that
// targets SDK 36; BACK finishes the activity instead. So from API 36 the back gesture is registered
// here and sent to the game as the Esc key (QuadSurface.onKey does this below API 36, where the key
// still reaches the view, so registering there is not needed).
private void razdorTakeBack() {
    getOnBackInvokedDispatcher().registerOnBackInvokedCallback(
            android.window.OnBackInvokedDispatcher.PRIORITY_DEFAULT,
            new android.window.OnBackInvokedCallback() {
                @Override
                public void onBackInvoked() {
                    QuadNative.surfaceOnKeyDown(android.view.KeyEvent.KEYCODE_BACK);
                    QuadNative.surfaceOnKeyUp(android.view.KeyEvent.KEYCODE_BACK);
                }
            });
}

// Razdor's self-update on Android (src/update/phone.rs calls these through the JNI, on the
// update's own thread; the game never waits on them). Each returns "" when it worked, else why
// not. The download is plain HttpURLConnection (the phone has no curl); the install hands the
// downloaded file to the system's PackageInstaller, which asks the player to confirm it.

private static final String RAZDOR_INSTALL_ACTION = "io.github.indicozy.razdor.INSTALL_STATUS";
private static final String RAZDOR_INSTALL_TOKEN = "io.github.indicozy.razdor.INSTALL_TOKEN";
private boolean razdorInstallReceiverRegistered = false;
// The random token of the install under way: a status broadcast counts only with this token
// (any app can send our action, but cannot read the PendingIntent that carries the token).
private String razdorInstallToken = null;
// How the installer ended the last session ("installed", "cancelled", "failed: <why>"), or ""
// while it has not ended. Set by the receiver, taken once by razdorInstallOutcome.
private volatile String razdorInstallOutcome = "";

// The installer's report: a confirmation screen to show, or why the install did not happen.
// The explicit intent (our package, our token) is the only way in; the confirmation is started
// only when it is the system installer's own (see razdorIsSystemInstaller).
private final BroadcastReceiver razdorInstallReceiver = new BroadcastReceiver() {
    @Override
    public void onReceive(Context context, Intent intent) {
        String expected = razdorInstallToken;
        String got = intent.getStringExtra(RAZDOR_INSTALL_TOKEN);
        if (expected == null || got == null || !expected.equals(got)) {
            return;
        }
        int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent confirm = intent.getParcelableExtra(Intent.EXTRA_INTENT);
            if (confirm != null && razdorIsSystemInstaller(context, confirm)) {
                // No URI grants go along: the confirmation needs none of ours.
                confirm.setFlags((confirm.getFlags()
                        & ~(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION
                        | Intent.FLAG_GRANT_PERSISTABLE_URI_PERMISSION | Intent.FLAG_GRANT_PREFIX_URI_PERMISSION))
                        | Intent.FLAG_ACTIVITY_NEW_TASK);
                context.startActivity(confirm);
            }
        } else if (status == PackageInstaller.STATUS_SUCCESS) {
            razdorInstallOutcome = "installed";
        } else {
            // The player cancelled on the installer's screen, or the install failed: Razdor's
            // window reads this (razdorInstallOutcome) and offers the update again or says why.
            String message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE);
            razdorInstallOutcome = status == PackageInstaller.STATUS_FAILURE_ABORTED
                    ? "cancelled" : "failed: " + message;
            Toast.makeText(context, "Razdor: " + message, Toast.LENGTH_LONG).show();
        }
    }
};

// Whether `confirm` is the confirmation activity of the system's own installer: its action is
// the installer's, and the activity it resolves to belongs to a system app. On API 30+ package
// visibility can hide the installer's activity from us (cargo-quad-apk cannot declare a
// <queries> entry), so resolveActivity may return null: that does not block the confirmation.
// The broadcast itself is already authenticated by the session's random token above.
private boolean razdorIsSystemInstaller(Context context, Intent confirm) {
    // PackageInstaller.ACTION_CONFIRM_INSTALL is hidden from the public SDK: its value, literally.
    if (!"android.content.pm.action.CONFIRM_INSTALL".equals(confirm.getAction())) {
        return false;
    }
    android.content.pm.ResolveInfo info = context.getPackageManager().resolveActivity(confirm, 0);
    if (info == null || info.activityInfo == null) {
        return true;
    }
    return (info.activityInfo.applicationInfo.flags & android.content.pm.ApplicationInfo.FLAG_SYSTEM) != 0;
}

// A random token of 128 bits, in hex.
private String razdorNewToken() {
    byte[] bytes = new byte[16];
    new java.security.SecureRandom().nextBytes(bytes);
    StringBuilder hex = new StringBuilder();
    for (byte b : bytes) {
        hex.append(String.format("%02x", b));
    }
    return hex.toString();
}

// The installer's report on the last session, taken: "" while it has not ended.
public String razdorInstallOutcome() {
    String outcome = razdorInstallOutcome;
    razdorInstallOutcome = "";
    return outcome;
}

// The folder the app keeps its own files in (cleared by Android, never shared).
public String razdorCacheDir() {
    return getCacheDir().getAbsolutePath();
}

// The app's own folder (src/ui/android.rs files_dir): the external files folder, else the internal one.
public String razdorFilesDir() {
    File dir = getExternalFilesDir(null);
    if (dir == null) {
        dir = getFilesDir();
    }
    return dir.getAbsolutePath();
}

// The performance log's lines (src/ui/perf_log.rs): key=value pairs, a text value quoted with its quotes
// made apostrophes. Each part is guarded on its own, so a part the system refuses is left out.
private static void razdorPut(StringBuilder b, String key, String value) {
    if (b.length() > 0) {
        b.append(' ');
    }
    b.append(key).append('=').append(value);
}

private static String razdorText(String text) {
    return "\"" + (text == null ? "" : text.replace('"', '\'')) + "\"";
}

private static String razdorMode(Display.Mode mode) {
    return mode.getPhysicalWidth() + "x" + mode.getPhysicalHeight() + "@" + mode.getRefreshRate();
}

// The device's line: the model, the SoC, Android's version and the memory. No serial number or id is read.
public String razdorDeviceInfo() {
    StringBuilder b = new StringBuilder();
    try {
        razdorPut(b, "manufacturer", razdorText(Build.MANUFACTURER));
    } catch (Throwable t) {
    }
    try {
        razdorPut(b, "model", razdorText(Build.MODEL));
    } catch (Throwable t) {
    }
    try {
        razdorPut(b, "device", razdorText(Build.DEVICE));
    } catch (Throwable t) {
    }
    try {
        razdorPut(b, "hardware", razdorText(Build.HARDWARE));
    } catch (Throwable t) {
    }
    try {
        if (Build.VERSION.SDK_INT >= 31) {
            razdorPut(b, "soc", razdorText(Build.SOC_MANUFACTURER + " " + Build.SOC_MODEL));
        }
    } catch (Throwable t) {
    }
    try {
        razdorPut(b, "android", razdorText(Build.VERSION.RELEASE));
        razdorPut(b, "sdk", String.valueOf(Build.VERSION.SDK_INT));
    } catch (Throwable t) {
    }
    try {
        ActivityManager am = (ActivityManager) getSystemService(ACTIVITY_SERVICE);
        ActivityManager.MemoryInfo info = new ActivityManager.MemoryInfo();
        am.getMemoryInfo(info);
        razdorPut(b, "ram_mb", String.valueOf(info.totalMem / (1024L * 1024L)));
        razdorPut(b, "low_memory", String.valueOf(info.lowMemory));
        razdorPut(b, "low_ram_device", String.valueOf(am.isLowRamDevice()));
    } catch (Throwable t) {
    }
    return b.toString();
}

// The display's line: the current mode, the top mode at this resolution, the refresh rates it offers, the
// window's preference after the vote (razdorPreferTopRefreshRate), the frame cap the activity read and the density.
public String razdorDisplayInfo() {
    StringBuilder b = new StringBuilder();
    Display display = null;
    try {
        display = Build.VERSION.SDK_INT >= 30 ? getDisplay() : getWindowManager().getDefaultDisplay();
    } catch (Throwable t) {
    }
    if (display != null) {
        try {
            razdorPut(b, "mode", razdorMode(display.getMode()));
        } catch (Throwable t) {
        }
        try {
            Display.Mode top = razdorTopMode(display);
            if (top != null) {
                razdorPut(b, "top", razdorMode(top));
            }
        } catch (Throwable t) {
        }
        try {
            Display.Mode current = display.getMode();
            java.util.TreeSet<Float> rates = new java.util.TreeSet<Float>();
            for (Display.Mode mode : display.getSupportedModes()) {
                if (mode.getPhysicalWidth() == current.getPhysicalWidth()
                        && mode.getPhysicalHeight() == current.getPhysicalHeight()) {
                    rates.add(mode.getRefreshRate());
                }
            }
            StringBuilder list = new StringBuilder();
            for (Float rate : rates) {
                if (list.length() > 0) {
                    list.append(',');
                }
                list.append(rate);
            }
            razdorPut(b, "rates", list.toString());
        } catch (Throwable t) {
        }
    }
    try {
        WindowManager.LayoutParams params = getWindow().getAttributes();
        razdorPut(b, "pref_mode", String.valueOf(params.preferredDisplayModeId));
        if (Build.VERSION.SDK_INT >= 30) {
            razdorPut(b, "pref_rate", String.valueOf(params.preferredRefreshRate));
        }
    } catch (Throwable t) {
    }
    try {
        razdorPut(b, "frame_cap", String.valueOf(razdorFrameCap()));
    } catch (Throwable t) {
    }
    try {
        razdorPut(b, "density", String.valueOf(getResources().getDisplayMetrics().density));
    } catch (Throwable t) {
    }
    return b.toString();
}

// The memory for the performance log's `mem:` line, at most every 5 s in the debug mode: the Java heap in use
// and its limit, the native heap in use (android.os.Debug), the memory the system has available and its
// low-memory threshold, and whether the system is low on memory. Each part guarded on its own.
public String razdorMemInfo() {
    StringBuilder b = new StringBuilder();
    try {
        Runtime rt = Runtime.getRuntime();
        razdorPut(b, "java_used_mb", String.valueOf((rt.totalMemory() - rt.freeMemory()) / (1024L * 1024L)));
        razdorPut(b, "java_max_mb", String.valueOf(rt.maxMemory() / (1024L * 1024L)));
    } catch (Throwable t) {
    }
    try {
        razdorPut(b, "native_heap_mb", String.valueOf(Debug.getNativeHeapAllocatedSize() / (1024L * 1024L)));
    } catch (Throwable t) {
    }
    try {
        ActivityManager am = (ActivityManager) getSystemService(ACTIVITY_SERVICE);
        ActivityManager.MemoryInfo info = new ActivityManager.MemoryInfo();
        am.getMemoryInfo(info);
        razdorPut(b, "avail_mb", String.valueOf(info.availMem / (1024L * 1024L)));
        razdorPut(b, "threshold_mb", String.valueOf(info.threshold / (1024L * 1024L)));
        razdorPut(b, "low_memory", String.valueOf(info.lowMemory));
    } catch (Throwable t) {
    }
    return b.toString();
}

// The phone's heat, every 60 s in the debug mode: the thermal status (API 29+), the thermal headroom in 10 s
// (API 30+; NaN where the phone does not forecast it), the battery's temperature in degrees C and whether the
// power save mode is on.
public String razdorThermalInfo() {
    StringBuilder b = new StringBuilder();
    PowerManager power = null;
    try {
        power = (PowerManager) getSystemService(POWER_SERVICE);
    } catch (Throwable t) {
    }
    if (power != null) {
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                razdorPut(b, "status", String.valueOf(power.getCurrentThermalStatus()));
            }
        } catch (Throwable t) {
        }
        try {
            if (Build.VERSION.SDK_INT >= 30) {
                razdorPut(b, "headroom", String.valueOf(power.getThermalHeadroom(10)));
            }
        } catch (Throwable t) {
        }
        try {
            razdorPut(b, "power_save", String.valueOf(power.isPowerSaveMode()));
        } catch (Throwable t) {
        }
    }
    try {
        Intent battery = registerReceiver(null, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
        if (battery != null) {
            int tenths = battery.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, -1);
            razdorPut(b, "battery_c", tenths < 0 ? "na" : String.valueOf(tenths / 10.0));
        }
    } catch (Throwable t) {
    }
    return b.toString();
}

// The phone's safe area in physical px (src/ui/display.rs reads it): "left,top,right,bottom,bl,br,tl,tr",
// the display cutout's insets and the radii of the four rounded corners. A corner the system does
// not report (before API 31) is -1; "" while the window has no insets yet. The system bars are left
// out: the game is in full screen, where they are hidden.
public String razdorSafeArea() {
    WindowInsets insets = getWindow().getDecorView().getRootWindowInsets();
    if (insets == null) {
        return "";
    }
    int left = 0;
    int top = 0;
    int right = 0;
    int bottom = 0;
    if (Build.VERSION.SDK_INT >= 28) {
        DisplayCutout cutout = insets.getDisplayCutout();
        if (cutout != null) {
            left = cutout.getSafeInsetLeft();
            top = cutout.getSafeInsetTop();
            right = cutout.getSafeInsetRight();
            bottom = cutout.getSafeInsetBottom();
        }
    }
    int bottomLeft = -1;
    int bottomRight = -1;
    int topLeft = -1;
    int topRight = -1;
    if (Build.VERSION.SDK_INT >= 31) {
        // RoundedCorner.POSITION_TOP_LEFT is 0, POSITION_TOP_RIGHT 1, POSITION_BOTTOM_RIGHT 2 and
        // POSITION_BOTTOM_LEFT 3 (API 31).
        bottomLeft = razdorCornerRadius(insets, 3);
        bottomRight = razdorCornerRadius(insets, 2);
        topLeft = razdorCornerRadius(insets, 0);
        topRight = razdorCornerRadius(insets, 1);
    }
    return left + "," + top + "," + right + "," + bottom + "," + bottomLeft + "," + bottomRight + "," + topLeft + "," + topRight;
}

// The on-screen keyboard's height in physical px, from the bottom edge (the IME inset); -1 while the
// window has no insets yet, 0 below API 30 (the keyboard is not measured there). Read every frame
// by src/ui/android.rs, which keeps this method's id.
public int razdorKeyboardInset() {
    WindowInsets insets = getWindow().getDecorView().getRootWindowInsets();
    if (insets == null) {
        return -1;
    }
    if (Build.VERSION.SDK_INT < 30) {
        return 0;
    }
    return Math.max(0, insets.getInsets(WindowInsets.Type.ime()).bottom);
}

// The radius of the rounded corner at `position`, 0 when the screen has none there, -1 when it
// cannot be read. Reflection: RoundedCorner is API 31, and this runs only from there.
private int razdorCornerRadius(WindowInsets insets, int position) {
    try {
        Object corner = insets.getClass().getMethod("getRoundedCorner", int.class).invoke(insets, position);
        if (corner == null) {
            return 0;
        }
        return (Integer) corner.getClass().getMethod("getRadius").invoke(corner);
    } catch (Exception e) {
        return -1;
    }
}

// The downloads under way, by the file each one writes: a piece or a hedge of a download is a download
// of its own (its own file), so a cancel of one file closes that connection alone
// (razdorDownloadCancelPath). The generation counts the cancels of all of them (razdorDownloadCancel):
// a download takes the generation it starts with, and stops when it has changed (a download started
// after a cancel runs).
private static final class RazdorDownload {
    final HttpURLConnection connection;
    volatile boolean cancelled;

    RazdorDownload(HttpURLConnection connection) {
        this.connection = connection;
    }
}
private static final java.util.Map<String, RazdorDownload> razdorDownloads = new java.util.concurrent.ConcurrentHashMap<String, RazdorDownload>();
private static final java.util.concurrent.atomic.AtomicLong razdorDownloadGeneration = new java.util.concurrent.atomic.AtomicLong();

// Stops every download under way (each razdorDownload returns "cancelled").
public void razdorDownloadCancel() {
    razdorDownloadGeneration.incrementAndGet();
    for (RazdorDownload download : razdorDownloads.values()) {
        download.connection.disconnect();
    }
}

// Stops the download of the file `path` (it returns "cancelled"); the other downloads run on. A cancel
// that comes before that download has started is not kept: the caller asks again while it waits.
public void razdorDownloadCancelPath(String path) {
    RazdorDownload download = razdorDownloads.get(path);
    if (download != null) {
        download.cancelled = true;
        download.connection.disconnect();
    }
}

// Whether a cancel came after the download with this generation started, or a cancel of its file came.
private static boolean razdorDownloadCancelled(long generation, RazdorDownload download) {
    return razdorDownloadGeneration.get() != generation || (download != null && download.cancelled);
}

// The file's size from a Content-Range header ("bytes 0-0/44619982"), -1 when it is not there.
private static long contentRangeTotal(String header) {
    if (header == null) {
        return -1;
    }
    int slash = header.lastIndexOf('/');
    if (slash < 0) {
        return -1;
    }
    try {
        return Long.parseLong(header.substring(slash + 1).trim());
    } catch (NumberFormatException e) {
        return -1;
    }
}

// Downloads `url` into the file `path`. `stallSeconds` is how long the link may go without an
// answer or a byte (the connect and read timeouts); `totalSeconds` caps the whole download.
// `rangeStart` and `rangeEnd` (inclusive) ask for those bytes only, with a Range request (-1 for
// the whole file; `rangeEnd` -1 is the file's end). Returns "" when the whole file is in, "206 <size>"
// when the range is in (<size> is the file's size, -1 when the server does not say), "200" when the
// server ignored the range (nothing is written), "HTTP <code>" for a refused status (with " retry-after <seconds>" after it when the server sent a Retry-After), "stalled: <why>"
// for a stall, "cancelled", "timeout: ..." at the cap, or the error.
public String razdorDownload(String url, String path, int stallSeconds, int totalSeconds, long rangeStart, long rangeEnd) {
    final long generation = razdorDownloadGeneration.get();
    long deadline = System.currentTimeMillis() + totalSeconds * 1000L;
    boolean ranged = rangeStart >= 0;
    HttpURLConnection connection = null;
    RazdorDownload download = null;
    try {
        connection = (HttpURLConnection) new URL(url).openConnection();
        download = new RazdorDownload(connection);
        razdorDownloads.put(path, download);
        if (razdorDownloadCancelled(generation, download)) {
            return "cancelled";
        }
        connection.setConnectTimeout(stallSeconds * 1000);
        connection.setReadTimeout(stallSeconds * 1000);
        connection.setRequestProperty("User-Agent", "razdor");
        if (ranged) {
            connection.setRequestProperty("Range", "bytes=" + rangeStart + "-" + (rangeEnd >= 0 ? String.valueOf(rangeEnd) : ""));
        }
        int code = connection.getResponseCode();
        if (ranged && code == 200) {
            return "200";
        }
        if (code / 100 != 2 || (ranged && code != 206)) {
            String retryAfter = connection.getHeaderField("Retry-After");
            return "HTTP " + code + (retryAfter == null ? "" : " retry-after " + retryAfter.trim());
        }
        long total = ranged ? contentRangeTotal(connection.getHeaderField("Content-Range")) : 0;
        int n = 1;
        try (InputStream in = connection.getInputStream(); FileOutputStream out = new FileOutputStream(path)) {
            byte[] buffer = new byte[65536];
            while (!razdorDownloadCancelled(generation, download) && System.currentTimeMillis() < deadline && (n = in.read(buffer)) > 0) {
                out.write(buffer, 0, n);
            }
        }
        if (razdorDownloadCancelled(generation, download)) {
            return "cancelled";
        }
        // The loop ended at the cap with the last read still running (n > 0), not at the end.
        if (n > 0) {
            return "timeout: the download took longer than " + totalSeconds + " s";
        }
        return ranged ? "206 " + total : "";
    } catch (java.net.SocketTimeoutException e) {
        return razdorDownloadCancelled(generation, download) ? "cancelled" : "stalled: " + e;
    } catch (Exception e) {
        return razdorDownloadCancelled(generation, download) ? "cancelled" : e.toString();
    } finally {
        if (download != null) {
            razdorDownloads.remove(path, download);
        }
        if (connection != null) {
            connection.disconnect();
        }
    }
}

// POSTs the file `bodyPath` (JSON, or a framed body) to `url` for the analytics (`telemetry`). `version` and
// `commit` go in the x-razdor-version and x-razdor-commit headers (`razdor_wire::paths`). Returns
// "HTTP <code>" and a newline, then the reply's body, whatever the status; a failure returns its text
// (the Rust side reads the first line: `update::parse_post_reply`). The stall and total limits are as
// razdorDownload's. Not compiled here: the first device run tests it.
public String razdorPost(String url, String bodyPath, String version, String commit, int stallSeconds, int totalSeconds) {
    HttpURLConnection connection = null;
    try {
        connection = (HttpURLConnection) new URL(url).openConnection();
        connection.setRequestMethod("POST");
        connection.setDoOutput(true);
        connection.setConnectTimeout(stallSeconds * 1000);
        connection.setReadTimeout(stallSeconds * 1000);
        connection.setRequestProperty("User-Agent", "razdor");
        connection.setRequestProperty("Content-Type", "application/json");
        connection.setRequestProperty("x-razdor-version", version);
        connection.setRequestProperty("x-razdor-commit", commit);
        connection.setFixedLengthStreamingMode(new java.io.File(bodyPath).length());
        try (java.io.InputStream in = new java.io.FileInputStream(bodyPath); java.io.OutputStream out = connection.getOutputStream()) {
            byte[] buffer = new byte[65536];
            int n;
            while ((n = in.read(buffer)) > 0) {
                out.write(buffer, 0, n);
            }
        }
        int code = connection.getResponseCode();
        String retryAfter = code / 100 != 2 ? connection.getHeaderField("Retry-After") : null;
        java.io.InputStream reply = code / 100 == 2 ? connection.getInputStream() : connection.getErrorStream();
        StringBuilder body = new StringBuilder();
        if (reply != null) {
            try (java.io.Reader reader = new java.io.InputStreamReader(reply, java.nio.charset.StandardCharsets.UTF_8)) {
                char[] chars = new char[4096];
                int n;
                while ((n = reader.read(chars)) > 0) {
                    body.append(chars, 0, n);
                }
            }
        }
        return "HTTP " + code + (retryAfter == null ? "" : " retry-after " + retryAfter.trim()) + "\n" + body;
    } catch (java.net.SocketTimeoutException e) {
        return "stalled: " + e;
    } catch (Exception e) {
        return e.toString();
    } finally {
        if (connection != null) {
            connection.disconnect();
        }
    }
}

// One cloud request (`cloud::http`, the Rust side's `Net`): `method` is GET, POST, PUT or DELETE; `key` is the
// account key, sent as the x-razdor-key header (`razdor_wire::paths::KEY_HEADER`), "" for none; `bodyPath` is the
// request body's file ("" for no body). `version` and `commit` go in the x-razdor-version and x-razdor-commit
// headers (`razdor_wire::paths::VERSION_HEADER`, `COMMIT_HEADER`). The reply's body is written to `replyPath` as bytes (a save is binary,
// so it never goes through a String). Returns "HTTP <code>", with " retry-after <seconds>" after it when the
// server sent a Retry-After; "stalled: <why>" for a stall, "timeout: ..." at the cap, or the error's text.
// The stall and total limits are as razdorDownload's. Called from the cloud worker's thread, never the UI's.
public String razdorRequest(String method, String url, String key, String bodyPath, String replyPath, String version, String commit, int stallSeconds, int totalSeconds) {
    long deadline = System.currentTimeMillis() + totalSeconds * 1000L;
    HttpURLConnection connection = null;
    try {
        connection = (HttpURLConnection) new URL(url).openConnection();
        connection.setRequestMethod(method);
        connection.setConnectTimeout(stallSeconds * 1000);
        connection.setReadTimeout(stallSeconds * 1000);
        connection.setRequestProperty("User-Agent", "razdor");
        connection.setRequestProperty("Content-Type", "application/octet-stream");
        connection.setRequestProperty("x-razdor-version", version);
        connection.setRequestProperty("x-razdor-commit", commit);
        if (key != null && !key.isEmpty()) {
            connection.setRequestProperty("x-razdor-key", key);
        }
        if (bodyPath != null && !bodyPath.isEmpty()) {
            connection.setDoOutput(true);
            connection.setFixedLengthStreamingMode(new java.io.File(bodyPath).length());
            try (java.io.InputStream in = new java.io.FileInputStream(bodyPath); java.io.OutputStream out = connection.getOutputStream()) {
                byte[] buffer = new byte[65536];
                int n;
                while ((n = in.read(buffer)) > 0) {
                    out.write(buffer, 0, n);
                }
            }
        }
        int code = connection.getResponseCode();
        String retryAfter = code / 100 != 2 ? connection.getHeaderField("Retry-After") : null;
        java.io.InputStream reply = code / 100 == 2 ? connection.getInputStream() : connection.getErrorStream();
        int n = 0;
        try (FileOutputStream out = new FileOutputStream(replyPath)) {
            if (reply != null) {
                try (java.io.InputStream in = reply) {
                    byte[] buffer = new byte[65536];
                    while (System.currentTimeMillis() < deadline && (n = in.read(buffer)) > 0) {
                        out.write(buffer, 0, n);
                    }
                }
            }
        }
        // The loop ended at the cap with the last read still running (n > 0), not at the end.
        if (n > 0) {
            return "timeout: the request took longer than " + totalSeconds + " s";
        }
        return "HTTP " + code + (retryAfter == null ? "" : " retry-after " + retryAfter.trim());
    } catch (java.net.SocketTimeoutException e) {
        return "stalled: " + e;
    } catch (Exception e) {
        return e.toString();
    } finally {
        if (connection != null) {
            connection.disconnect();
        }
    }
}

// Fetches `url` for a copy the app keeps: `etag` and `lastModified` ("" when there is none) are sent as
// If-None-Match and If-Modified-Since. Returns "304" when the copy is current (nothing is written), else
// "200\n<ETag>\n<Last-Modified>" (empty lines for the headers the server did not send) with the body written
// to `path`; a refusal, a stall, a timeout or an error comes back as razdorDownload words them.
public String razdorFetchConditional(String url, String path, int stallSeconds, int totalSeconds, String etag, String lastModified) {
    long deadline = System.currentTimeMillis() + totalSeconds * 1000L;
    HttpURLConnection connection = null;
    try {
        connection = (HttpURLConnection) new URL(url).openConnection();
        connection.setConnectTimeout(stallSeconds * 1000);
        connection.setReadTimeout(stallSeconds * 1000);
        connection.setRequestProperty("User-Agent", "razdor");
        if (etag != null && !etag.isEmpty()) {
            connection.setRequestProperty("If-None-Match", etag);
        }
        if (lastModified != null && !lastModified.isEmpty()) {
            connection.setRequestProperty("If-Modified-Since", lastModified);
        }
        int code = connection.getResponseCode();
        if (code == 304) {
            return "304";
        }
        if (code / 100 != 2) {
            String retryAfter = connection.getHeaderField("Retry-After");
            return "HTTP " + code + (retryAfter == null ? "" : " retry-after " + retryAfter.trim());
        }
        String newEtag = connection.getHeaderField("ETag");
        String newModified = connection.getHeaderField("Last-Modified");
        int n = 1;
        try (InputStream in = connection.getInputStream(); FileOutputStream out = new FileOutputStream(path)) {
            byte[] buffer = new byte[65536];
            while (System.currentTimeMillis() < deadline && (n = in.read(buffer)) > 0) {
                out.write(buffer, 0, n);
            }
        }
        // The loop ended at the cap with the last read still running (n > 0), not at the end.
        if (n > 0) {
            return "timeout: the download took longer than " + totalSeconds + " s";
        }
        return "200\n" + (newEtag == null ? "" : newEtag.trim()) + "\n" + (newModified == null ? "" : newModified.trim());
    } catch (java.net.SocketTimeoutException e) {
        return "stalled: " + e;
    } catch (Exception e) {
        return e.toString();
    } finally {
        if (connection != null) {
            connection.disconnect();
        }
    }
}

// Installs the APK at `path` over this app: the file is copied into an installer session
// (before this returns, so the caller may delete it), and the session is committed. The
// installer then asks the player to confirm (or says why not) through razdorInstallReceiver.
public String razdorInstall(String path) {
    PackageInstaller.Session session = null;
    try {
        PackageInstaller installer = getPackageManager().getPackageInstaller();
        File file = new File(path);
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setSize(file.length());
        int id = installer.createSession(params);
        session = installer.openSession(id);
        try (InputStream in = new FileInputStream(file); OutputStream out = session.openWrite("razdor.apk", 0, file.length())) {
            byte[] buffer = new byte[65536];
            int n;
            while ((n = in.read(buffer)) > 0) {
                out.write(buffer, 0, n);
            }
            session.fsync(out);
        }
        if (!razdorInstallReceiverRegistered) {
            IntentFilter filter = new IntentFilter(RAZDOR_INSTALL_ACTION);
            if (Build.VERSION.SDK_INT >= 33) {
                registerReceiver(razdorInstallReceiver, filter, Context.RECEIVER_NOT_EXPORTED);
            } else {
                // Before API 33 the receiver is exported; the token is what keeps others out.
                registerReceiver(razdorInstallReceiver, filter);
            }
            razdorInstallReceiverRegistered = true;
        }
        razdorInstallToken = razdorNewToken();
        Intent report = new Intent(RAZDOR_INSTALL_ACTION).setPackage(getPackageName());
        report.putExtra(RAZDOR_INSTALL_TOKEN, razdorInstallToken);
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= 31) {
            // The installer fills in the status, so the intent must be mutable (API 31+).
            flags |= PendingIntent.FLAG_MUTABLE;
        }
        PendingIntent pending = PendingIntent.getBroadcast(this, id, report, flags);
        session.commit(pending.getIntentSender());
        return "";
    } catch (Exception e) {
        if (session != null) {
            try {
                session.abandon();
            } catch (Exception ignored) {
                // The session is gone already: nothing to undo.
            }
        }
        return e.toString();
    } finally {
        if (session != null) {
            session.close();
        }
    }
}

// The system's document picker (Storage Access Framework) for «Добавить карту…» (src/ui/map_import.rs,
// razdorPickFile) and for «Обновить игру из архива…» (src/ui/game_import.rs, razdorPickArchive). Its
// answer comes back in miniquad's onActivityResult, which hands it to razdorOnActivityResult (no
// AndroidX). A map is copied into the app's cache, because the game reads a file, not a content URI.
// An archive is not copied: its descriptor goes to Rust, which reads it in place (a stream that cannot
// seek is copied there). razdorPickOutcome is the game's poll: "" while the picker is open or the copy
// runs, "cancel", "error: <why>", "ok\n<name>\n<path>" (a map copy) or "fd\n<name>\n<size>\n<fd>" (an
// archive; size is -1 when the document does not say).
private static final int RAZDOR_PICK_REQUEST = 7301;
// "" until the picker answers; then as razdorPickOutcome describes.
private volatile String razdorPickResult = "";
// True while the picker is open for a game archive (see above).
private volatile boolean razdorPickingArchive = false;

// The map picker, on the UI thread. See razdorStartPicker.
public String razdorPickFile() {
    return razdorStartPicker(false);
}

// The archive picker, on the UI thread. See razdorStartPicker.
public String razdorPickArchive() {
    return razdorStartPicker(true);
}

// Opens the picker on the UI thread. "" once it is requested; a failure to open it is the poll's
// answer ("error: ..."), so the game learns of it from razdorPickOutcome.
private String razdorStartPicker(final boolean archive) {
    razdorPickResult = "";
    razdorPickingArchive = archive;
    runOnUiThread(new Runnable() {
        @Override
        public void run() {
            try {
                Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType("*/*");
                startActivityForResult(intent, RAZDOR_PICK_REQUEST);
            } catch (Exception e) {
                razdorPickResult = "error: " + e;
            }
        }
    });
    return "";
}

// The game's poll (see above). Taken as it is: the answer is kept until it is read.
public String razdorPickOutcome() {
    return razdorPickResult;
}

// The system's document creator (Storage Access Framework) for the exports of the Load window's
// «Перенос…» (src/ui/transfer.rs). razdorSetExportSource names the file the export copies (in the app's
// cache); razdorCreateDocument opens the creator with the suggested name and MIME type. The picked
// file gets the copy on a thread; razdorExportOutcome is the game's poll: "" while the creator is open
// or the copy runs, "ok", "cancel" or "error: <code>" (a short code: start, no-output, copy).
private static final int RAZDOR_EXPORT_REQUEST = 7302;
// The file the export copies, as the game set it (razdorSetExportSource).
private volatile String razdorExportSource = "";
// "" until the creator answers; then as razdorExportOutcome describes.
private volatile String razdorExportResult = "";

// Names the file the next export copies. Called from the game's thread.
public void razdorSetExportSource(String path) {
    razdorExportSource = path;
}

// Opens the creator on the UI thread. "" once it is requested; a failure to open it is the poll's
// answer ("error: ..."), so the game learns of it from razdorExportOutcome.
public String razdorCreateDocument(final String name, final String mime) {
    razdorExportResult = "";
    runOnUiThread(new Runnable() {
        @Override
        public void run() {
            try {
                Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
                intent.addCategory(Intent.CATEGORY_OPENABLE);
                intent.setType(mime);
                intent.putExtra(Intent.EXTRA_TITLE, name);
                startActivityForResult(intent, RAZDOR_EXPORT_REQUEST);
            } catch (Exception e) {
                // A short code only: the game logs it and shows its own text.
                razdorExportResult = "error: start";
            }
        }
    });
    return "";
}

// The export's poll (see above). Taken as it is: the answer is kept until it is read.
public String razdorExportOutcome() {
    return razdorExportResult;
}

// The creator's answer: the copy of the export source into the picked file, on a thread (a big
// file must not stall the activity).
private void razdorExportAnswer(int resultCode, Intent data) {
    if (resultCode != RESULT_OK || data == null || data.getData() == null) {
        razdorExportResult = "cancel";
        return;
    }
    final Uri uri = data.getData();
    final String source = razdorExportSource;
    new Thread(new Runnable() {
        @Override
        public void run() {
            razdorExportResult = razdorCopyExport(source, uri);
        }
    }).start();
}

// Copies the file `source` into the document `uri`; returns the answer for the poll.
private String razdorCopyExport(String source, Uri uri) {
    try (InputStream in = new FileInputStream(source); OutputStream out = getContentResolver().openOutputStream(uri, "wt")) {
        if (out == null) {
            return "error: no-output";
        }
        byte[] buffer = new byte[65536];
        int n;
        while ((n = in.read(buffer)) > 0) {
            out.write(buffer, 0, n);
        }
        return "ok";
    } catch (Exception e) {
        return "error: copy";
    }
}

// The folder picker for the saves of an older release (src/ui/saves_move.rs): the player picks the
// shared «Razdor» folder (the picker opens at it), and its saves folder is copied into the app's cache
// (`old-saves`, the same cache the game reads): the saves folder with its settings.json and its hub folder
// (the installed maps and mods). Razdor reads the copy with its own rules (transfer::import_folder, hub::import_old). razdorOldSavesOutcome is the game's poll: "" while the
// picker is open or the copy runs, "cancel", "wrong" (the folder holds no saves), "error: <code>", or
// "copied" (the copy is in the cache, ready to import). razdorOldSavesProgress is the copy's progress for
// the window: "" until a folder is picked, then "copied/total" (total -1 while the files are counted).
private static final int RAZDOR_OLD_PICK_REQUEST = 7303;
private static final long RAZDOR_OLD_LIMIT = 512L * 1024 * 1024;
private volatile String razdorOldSavesResult = "";
// The copy's progress (razdorOldSavesProgress): razdorOldCopying from the picked folder on; the copy
// thread alone writes the counts, the files copied so far (razdorOldDone) and their total (razdorOldTotal).
private volatile boolean razdorOldCopying = false;
private volatile int razdorOldDone = 0;
private volatile int razdorOldTotal = -1;

// Opens the folder picker on the UI thread, at the shared «Razdor» folder. Its answer is the poll's.
public String razdorPickOldSaves() {
    razdorOldSavesResult = "";
    razdorOldCopying = false;
    runOnUiThread(new Runnable() {
        @Override
        public void run() {
            try {
                Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE);
                intent.putExtra(android.provider.DocumentsContract.EXTRA_INITIAL_URI,
                        android.provider.DocumentsContract.buildDocumentUri("com.android.externalstorage.documents", "primary:Razdor"));
                startActivityForResult(intent, RAZDOR_OLD_PICK_REQUEST);
            } catch (Exception e) {
                razdorOldSavesResult = "error: start";
            }
        }
    });
    return "";
}

// The poll of razdorPickOldSaves (see above). Taken as it is: the answer is kept until it is read.
public String razdorOldSavesOutcome() {
    return razdorOldSavesResult;
}

// The copy's progress, for the window of ui::saves_move: "" until a folder is picked, then "done/total"
// (the files copied so far; the total is -1 while the folder is being counted).
public String razdorOldSavesProgress() {
    if (!razdorOldCopying) {
        return "";
    }
    return razdorOldDone + "/" + razdorOldTotal;
}

// The folder the player picked: its saves are copied on a thread. A folder with a «saves» folder in it
// is the shared Razdor folder; a folder with settings.json or manual in it is the saves folder itself.
private void razdorOldAnswer(int resultCode, Intent data) {
    if (resultCode != RESULT_OK || data == null || data.getData() == null) {
        razdorOldSavesResult = "cancel";
        return;
    }
    final Uri tree = data.getData();
    razdorOldDone = 0;
    razdorOldTotal = -1;
    razdorOldCopying = true;
    new Thread(new Runnable() {
        @Override
        public void run() {
            razdorOldSavesResult = razdorCopyOldSaves(tree);
        }
    }).start();
}

// One file of the copy: its document id in the picked folder, and its place in the cache's old-saves.
private static final class RazdorOldDoc {
    final String id;
    final File dest;

    RazdorOldDoc(String id, File dest) {
        this.id = id;
        this.dest = dest;
    }
}

// Copies the saves of the picked folder `tree` into the cache's old-saves; returns the poll's answer.
// The files are listed first (so the window can show how many there are), then copied one by one.
private String razdorCopyOldSaves(Uri tree) {
    try {
        File dest = new File(getCacheDir(), "old-saves");
        razdorDeleteTree(dest);
        String root = android.provider.DocumentsContract.getTreeDocumentId(tree);
        String from = razdorChildNamed(tree, root, "saves");
        String settings = razdorChildNamed(tree, root, "settings.json");
        String hub = razdorChildNamed(tree, root, "hub");
        long[] budget = new long[] {RAZDOR_OLD_LIMIT};
        java.util.ArrayList<RazdorOldDoc> docs = new java.util.ArrayList<>();
        if (from != null) {
            // The shared folder: its saves, its settings and its hub folder (the installed maps and mods).
            razdorListDocs(tree, from, dest, 0, budget, docs);
            if (settings != null) {
                docs.add(new RazdorOldDoc(settings, new File(dest, "settings.json")));
            }
            if (hub != null) {
                razdorListDocs(tree, hub, new File(dest, "hub"), "", 0, budget, docs);
            }
        } else if (settings != null || razdorChildNamed(tree, root, "manual") != null) {
            // The saves folder itself (its hub folder comes with it, as a child).
            razdorListDocs(tree, root, dest, 0, budget, docs);
        } else if (hub != null) {
            razdorListDocs(tree, hub, new File(dest, "hub"), "", 0, budget, docs);
        } else {
            return "wrong";
        }
        razdorOldTotal = docs.size();
        for (RazdorOldDoc doc : docs) {
            razdorCopyDoc(tree, doc);
            razdorOldDone++;
        }
        return "copied";
    } catch (java.io.IOException e) {
        return "error: copy";
    } catch (Exception e) {
        return "error: picked";
    }
}

// The id of the child of the document `parent` named `name`, or null.
private String razdorChildNamed(Uri tree, String parent, String name) {
    Uri children = android.provider.DocumentsContract.buildChildDocumentsUriUsingTree(tree, parent);
    try (Cursor cursor = getContentResolver().query(children, new String[] {android.provider.DocumentsContract.Document.COLUMN_DOCUMENT_ID, android.provider.DocumentsContract.Document.COLUMN_DISPLAY_NAME}, null, null, null)) {
        while (cursor != null && cursor.moveToNext()) {
            if (name.equals(cursor.getString(1))) {
                return cursor.getString(0);
            }
        }
    }
    return null;
}

// Lists the files of the document `parent` (a folder of `tree`) into `out`, each with its place under
// `dest`. Folders nest at most 6 deep; the files' declared sizes together stay within the budget
// (RAZDOR_OLD_LIMIT), else IOException.
private void razdorListDocs(Uri tree, String parent, File dest, int depth, long[] budget, java.util.ArrayList<RazdorOldDoc> out) throws java.io.IOException {
    razdorListDocs(tree, parent, dest, null, depth, budget, out);
}

// The same, with `rel` the folder's path inside the hub (the hub's own is ""), or null where no folder is
// left out (the saves). The hub's folders that razdorHubSkip names are not taken.
private void razdorListDocs(Uri tree, String parent, File dest, String rel, int depth, long[] budget, java.util.ArrayList<RazdorOldDoc> out) throws java.io.IOException {
    Uri children = android.provider.DocumentsContract.buildChildDocumentsUriUsingTree(tree, parent);
    String[] columns = {android.provider.DocumentsContract.Document.COLUMN_DOCUMENT_ID, android.provider.DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            android.provider.DocumentsContract.Document.COLUMN_MIME_TYPE, android.provider.DocumentsContract.Document.COLUMN_SIZE};
    try (Cursor cursor = getContentResolver().query(children, columns, null, null, null)) {
        while (cursor != null && cursor.moveToNext()) {
            String id = cursor.getString(0);
            String name = cursor.getString(1);
            String mime = cursor.getString(2);
            long size = cursor.isNull(3) ? 0 : cursor.getLong(3);
            if (name == null || name.isEmpty() || name.contains("/") || name.equals(".") || name.equals("..")) {
                continue;
            }
            if (android.provider.DocumentsContract.Document.MIME_TYPE_DIR.equals(mime)) {
                String childRel = rel == null ? null : (rel.isEmpty() ? name : rel + "/" + name);
                if (depth < 6 && (childRel == null || !razdorHubSkip(childRel))) {
                    razdorListDocs(tree, id, new File(dest, name), childRel, depth + 1, budget, out);
                }
                continue;
            }
            budget[0] -= size;
            if (budget[0] < 0) {
                throw new java.io.IOException("too big");
            }
            out.add(new RazdorOldDoc(id, new File(dest, name)));
        }
    }
}

// Copies the file `doc` of `tree` to its place in the cache; its folder is made first.
private void razdorCopyDoc(Uri tree, RazdorOldDoc doc) throws java.io.IOException {
    File folder = doc.dest.getParentFile();
    if (folder != null && !folder.isDirectory() && !folder.mkdirs()) {
        throw new java.io.IOException("folder");
    }
    Uri uri = android.provider.DocumentsContract.buildDocumentUriUsingTree(tree, doc.id);
    try (InputStream in = getContentResolver().openInputStream(uri); OutputStream out = new FileOutputStream(doc.dest)) {
        if (in == null) {
            throw new java.io.IOException("no input");
        }
        byte[] buffer = new byte[65536];
        int n;
        while ((n = in.read(buffer)) > 0) {
            out.write(buffer, 0, n);
        }
    }
}

// The hub's folders the move leaves out (`rel` is the folder's path inside the hub): the catalog's cache and
// the downloads (the hub fetches them again), and a mod's merged game folder (a copy of the whole game,
// built again from the base install) with its archives and build leftovers. Their copies would fill the
// move's budget (RAZDOR_OLD_LIMIT) for nothing; the mod's files, manifest and records are taken.
private static boolean razdorHubSkip(String rel) {
    if (rel.equals("cache") || rel.equals("downloads")) {
        return true;
    }
    String[] parts = rel.split("/");
    return parts.length == 3 && parts[0].equals("mods") && (parts[2].equals("game") || parts[2].equals("archives") || parts[2].equals("archives.tmp") || parts[2].equals("files.tmp"));
}

// Deletes the folder `dir` and what is in it (a copy left by an earlier try).
private void razdorDeleteTree(File dir) {
    File[] children = dir.listFiles();
    if (children != null) {
        for (File child : children) {
            razdorDeleteTree(child);
        }
    }
    dir.delete();
}

// Called from miniquad's own onActivityResult (the MAIN_ACTIVITY_ON_ACTIVITY_RESULT section at
// the end of this file): MainActivity already defines that method, so it can't be overridden here.
private void razdorOnActivityResult(int requestCode, int resultCode, Intent data) {
    if (requestCode == RAZDOR_EXPORT_REQUEST) {
        razdorExportAnswer(resultCode, data);
        return;
    }
    if (requestCode == RAZDOR_OLD_PICK_REQUEST) {
        razdorOldAnswer(resultCode, data);
        return;
    }
    if (requestCode != RAZDOR_PICK_REQUEST) {
        return;
    }
    if (resultCode != RESULT_OK || data == null || data.getData() == null) {
        razdorPickResult = "cancel";
        return;
    }
    final Uri uri = data.getData();
    final boolean archive = razdorPickingArchive;
    // A thread: the copy of a big file, or a document's open, must not stall the activity.
    new Thread(new Runnable() {
        @Override
        public void run() {
            razdorPickResult = archive ? razdorOpenArchive(uri) : razdorCopyPicked(uri);
        }
    }).start();
}

// The picked document's display name, with its line breaks taken out; "picked" when there is none
// (its extension decides what the file is).
private String razdorDisplayName(Uri uri) {
    String name = "picked";
    try (Cursor cursor = getContentResolver().query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
        if (cursor != null && cursor.moveToFirst()) {
            String display = cursor.getString(0);
            if (display != null && !display.isEmpty()) {
                name = display.replace('\n', ' ').replace('\r', ' ');
            }
        }
    } catch (Exception e) {
        // No display name: the file keeps the name "picked".
    }
    return name;
}

// The picked document's size from OpenableColumns.SIZE, -1 when the document does not say.
private long razdorArchiveSize(Uri uri) {
    try (Cursor cursor = getContentResolver().query(uri, new String[] {OpenableColumns.SIZE}, null, null, null)) {
        if (cursor != null && cursor.moveToFirst() && !cursor.isNull(0)) {
            return cursor.getLong(0);
        }
    } catch (Exception e) {
        // No size: the room check is left to the copy's own failure.
    }
    return -1;
}

// Opens the picked archive for reading in place: the descriptor is detached from the ParcelFileDescriptor
// (so nothing closes it here) and handed to Rust, which owns it from then on.
private String razdorOpenArchive(Uri uri) {
    String name = razdorDisplayName(uri);
    long size = razdorArchiveSize(uri);
    try {
        ParcelFileDescriptor pfd = getContentResolver().openFileDescriptor(uri, "r");
        if (pfd == null) {
            return "error: the file has no data";
        }
        return "fd\n" + name + "\n" + size + "\n" + pfd.detachFd();
    } catch (Exception e) {
        return "error: " + e;
    }
}

// Copies the picked document into the app's cache folder; returns the answer for the poll.
private String razdorCopyPicked(Uri uri) {
    String name = razdorDisplayName(uri);
    File dir = new File(getCacheDir(), "razdor-import");
    dir.mkdirs();
    File copy = new File(dir, "picked-" + System.currentTimeMillis());
    try (InputStream in = getContentResolver().openInputStream(uri); OutputStream out = new FileOutputStream(copy)) {
        if (in == null) {
            copy.delete();
            return "error: the file has no data";
        }
        byte[] buffer = new byte[65536];
        int n;
        while ((n = in.read(buffer)) > 0) {
            out.write(buffer, 0, n);
        }
    } catch (Exception e) {
        copy.delete();
        return "error: " + e;
    }
    return "ok\n" + name + "\n" + copy.getAbsolutePath();
}

// Asks Android for the display's highest refresh rate at its current resolution. In the phone's
// dynamic refresh mode Android gives an app 60 Hz unless the app states a preference, and the game
// holds about 120 fps on such phones. Razdor's own: the original is a desktop game. Called on
// create and on each focus gain (some ROMs reset the window attributes after a dialog). Never
// fatal: on any failure the system keeps its own choice.
private void razdorPreferTopRefreshRate() {
    if (Build.VERSION.SDK_INT < 23) {
        return;
    }
    try {
        Display display = Build.VERSION.SDK_INT >= 30 ? getDisplay() : getWindowManager().getDefaultDisplay();
        if (display == null) {
            return;
        }
        Display.Mode current = display.getMode();
        // With a frame rate cap («Ограничение FPS», written to the app folder by src/ui/frame_cap.rs) the app
        // asks for the cap's rate instead: the lowest mode at least that fast, else the top one.
        int cap = razdorFrameCap();
        Display.Mode best = cap > 0 ? razdorModeAtLeast(display, cap) : null;
        if (best == null) {
            best = razdorTopMode(display);
        }
        if (best == null) {
            return;
        }
        WindowManager.LayoutParams params = getWindow().getAttributes();
        if (best.getRefreshRate() > current.getRefreshRate() || best.getModeId() != params.preferredDisplayModeId) {
            params.preferredDisplayModeId = best.getModeId();
            if (Build.VERSION.SDK_INT >= 30) {
                // Some OEM ROMs read the rate itself, not the mode id.
                params.preferredRefreshRate = cap > 0 ? cap : best.getRefreshRate();
            }
            getWindow().setAttributes(params);
        }
    } catch (Throwable t) {
        // Not fatal: the system keeps its own refresh rate choice.
    }
}

// The display's mode with the highest refresh rate at its current resolution, or null. Used by
// the window's preference (razdorPreferTopRefreshRate) and by the surface's vote below.
private Display.Mode razdorTopMode(Display display) {
    Display.Mode current = display.getMode();
    Display.Mode best = null;
    for (Display.Mode mode : display.getSupportedModes()) {
        if (mode.getPhysicalWidth() != current.getPhysicalWidth()
                || mode.getPhysicalHeight() != current.getPhysicalHeight()) {
            continue;
        }
        if (best == null || mode.getRefreshRate() > best.getRefreshRate()) {
            best = mode;
        }
    }
    return best;
}

// The frame rate cap the settings chose (30 or 60; 0 for none): the file src/ui/frame_cap.rs writes to the app
// folder when the setting changes. Never fatal: a missing or unreadable file means no cap.
private int razdorFrameCap() {
    try {
        java.io.BufferedReader reader = new java.io.BufferedReader(new java.io.FileReader("/storage/emulated/0/Razdor/frame-cap"));
        try {
            int cap = Integer.parseInt(reader.readLine().trim());
            return cap == 30 || cap == 60 ? cap : 0;
        } finally {
            reader.close();
        }
    } catch (Throwable t) {
        return 0;
    }
}

// The mode with the lowest refresh rate at least `cap` at the current resolution, or null.
private Display.Mode razdorModeAtLeast(Display display, int cap) {
    Display.Mode current = display.getMode();
    Display.Mode found = null;
    for (Display.Mode mode : display.getSupportedModes()) {
        if (mode.getPhysicalWidth() != current.getPhysicalWidth()
                || mode.getPhysicalHeight() != current.getPhysicalHeight()) {
            continue;
        }
        if (mode.getRefreshRate() + 0.5f < cap) {
            continue;
        }
        if (found == null || mode.getRefreshRate() < found.getRefreshRate()) {
            found = mode;
        }
    }
    return found;
}

// The surface vote (API 30+). miniquad draws into a SurfaceView, and the frame rate that counts
// for the panel is the one the surface asks for, not only the window's: adaptive refresh (OnePlus's
// ADFR) drops a game to 60 Hz while no finger touches the screen unless the surface says it is a
// game. Razdor's, like razdorPreferTopRefreshRate. Voted on each new surface (surfaceCreated), so
// a recreated surface is voted again. Never fatal.
private void razdorWatchSurfaceFrameRate() {
    if (Build.VERSION.SDK_INT < 30) {
        return;
    }
    try {
        view.getHolder().addCallback(new SurfaceHolder.Callback() {
            @Override
            public void surfaceCreated(SurfaceHolder holder) {
                razdorVoteSurfaceFrameRate(holder.getSurface());
            }

            @Override
            public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
            }

            @Override
            public void surfaceDestroyed(SurfaceHolder holder) {
            }
        });
        // The surface may already exist (then no callback comes for it).
        Surface now = view.getHolder().getSurface();
        if (now != null && now.isValid()) {
            razdorVoteSurfaceFrameRate(now);
        }
    } catch (Throwable t) {
        // Not fatal: the system keeps its own choice.
    }
}

// Asks the surface for the display's top refresh rate (API 30: the 2-argument form; API 31+: the
// 3-argument form, which lets the system change the rate at any time), and the view for the
// game category (API 35+: REQUESTED_FRAME_RATE_CATEGORY_HIGH). Each call is guarded on its own.
private void razdorVoteSurfaceFrameRate(Surface surface) {
    try {
        Display display = getDisplay();
        Display.Mode best = display == null ? null : razdorTopMode(display);
        int cap = razdorFrameCap();
        if (best != null) {
            // With a frame rate cap the surface asks for the cap's rate (the settings' «Ограничение FPS»).
            float rate = cap > 0 ? cap : best.getRefreshRate();
            if (Build.VERSION.SDK_INT >= 31) {
                surface.setFrameRate(rate, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE,
                        Surface.CHANGE_FRAME_RATE_ALWAYS);
            } else {
                surface.setFrameRate(rate, Surface.FRAME_RATE_COMPATIBILITY_FIXED_SOURCE);
            }
        }
    } catch (Throwable t) {
        // Not fatal: the surface keeps the system's default vote.
    }
    try {
        if (Build.VERSION.SDK_INT >= 35) {
            view.setRequestedFrameRate(View.REQUESTED_FRAME_RATE_CATEGORY_HIGH);
        }
    } catch (Throwable t) {
        // Not fatal: the view keeps the system's default.
    }
}

// Full screen (the settings' «Экран» row, src/ui/display.rs): the system bars are hidden, and a
// swipe from the edge shows them for a moment. Razdor's flag: on again when the window regains
// the focus (Android drops the immersive state after a dialog, e.g. the package installer).
private volatile boolean razdorImmersive = false;

// Full screen (`on`) hides the status and navigation bars. Windowed keeps the status bar hidden
// (as the fullscreen theme did before 1.0.4) and shows the navigation bar. Called from the game's
// thread; the window is changed on the UI thread.
public void razdorSetImmersive(final boolean on) {
    razdorImmersive = on;
    runOnUiThread(new Runnable() {
        @Override
        public void run() {
            razdorApplyImmersive(on);
        }
    });
}

private void razdorApplyImmersive(boolean on) {
    View decor = getWindow().getDecorView();
    if (Build.VERSION.SDK_INT >= 30) {
        getWindow().setDecorFitsSystemWindows(!on);
        WindowInsetsController controller = getWindow().getInsetsController();
        if (controller != null) {
            if (on) {
                controller.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                controller.hide(WindowInsets.Type.systemBars());
            } else {
                controller.show(WindowInsets.Type.navigationBars());
                controller.hide(WindowInsets.Type.statusBars());
            }
        }
    } else if (on) {
        decor.setSystemUiVisibility(View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                | View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN);
    } else {
        decor.setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN);
    }
    if (Build.VERSION.SDK_INT >= 28) {
        // Draw into the notch's area too in full screen, so the game fills the screen.
        WindowManager.LayoutParams params = getWindow().getAttributes();
        params.layoutInDisplayCutoutMode = on ? WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
                : WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_DEFAULT;
        getWindow().setAttributes(params);
    }
}

// Quitting («Выход»): the app leaves the screen at once, with the system's own animation, and the
// game writes its saves off the screen (src/ui/android.rs, `hide_for_exit`; `exit_now` in
// src/main.rs). Called from the game's thread; the move is made on the UI thread. Without it the
// window stays frozen on the screen until the process is gone, and the system removes it only
// after it notices the death.
public void razdorKeepAwake(final boolean on) {
    runOnUiThread(new Runnable() {
        @Override
        public void run() {
            if (on) {
                getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                getWindow().clearFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
        }
    });
}

public void razdorHideForExit() {
    runOnUiThread(new Runnable() {
        @Override
        public void run() {
            moveTaskToBack(true);
        }
    });
}

@Override
public void onWindowFocusChanged(boolean hasFocus) {
    super.onWindowFocusChanged(hasFocus);
    if (hasFocus) {
        razdorPreferTopRefreshRate();
    }
    if (hasFocus && razdorImmersive) {
        razdorApplyImmersive(true);
    }
}

@Override
public boolean dispatchKeyEvent(KeyEvent event) {
    int code = event.getKeyCode();
    if (code == KeyEvent.KEYCODE_VOLUME_UP || code == KeyEvent.KEYCODE_VOLUME_DOWN || code == KeyEvent.KEYCODE_VOLUME_MUTE) {
        if (event.getAction() == KeyEvent.ACTION_DOWN) {
            int direction = code == KeyEvent.KEYCODE_VOLUME_UP ? AudioManager.ADJUST_RAISE
                : code == KeyEvent.KEYCODE_VOLUME_DOWN ? AudioManager.ADJUST_LOWER
                : AudioManager.ADJUST_TOGGLE_MUTE;
            ((AudioManager) getSystemService(AUDIO_SERVICE)).adjustStreamVolume(AudioManager.STREAM_MUSIC, direction, AudioManager.FLAG_SHOW_UI);
        }
        return true;
    }
    return super.dispatchKeyEvent(event);
}

//% END

//% RESIZING_LAYOUT_ON_APPLY_WINDOW_INSETS

// Returned early on API 30+: the IME (keyboard) inset is left out of the padding. Below 30
// miniquad's own code does nothing, so it is left as it is.
if (Build.VERSION.SDK_INT >= 30) {
    Insets sysInsets = insets.getInsets(WindowInsets.Type.systemBars());
    v.setPadding(sysInsets.left, sysInsets.top, sysInsets.right, sysInsets.bottom);
    return insets;
}

//% END

//% MAIN_ACTIVITY_ON_CREATE

setVolumeControlStream(AudioManager.STREAM_MUSIC);
razdorPreferTopRefreshRate();
razdorWatchSurfaceFrameRate();
razdorWatchSurfaceLifecycle();
if (Build.VERSION.SDK_INT >= 36) {
    razdorTakeBack();
}

//% END

//% MAIN_ACTIVITY_ON_RESUME

razdorNoteLifecycle(1);

//% END

//% MAIN_ACTIVITY_ON_ACTIVITY_RESULT

razdorOnActivityResult(requestCode, resultCode, data);

//% END

//% MAIN_ACTIVITY_ON_PAUSE

razdorNoteLifecycle(0);
// The session slot is written now, while the activity still runs: the frame loop stops in the
// background, so the Rust side (src/ui/android.rs, razdorOnPause) cannot write it on a frame.
razdorOnPause();

//% END
