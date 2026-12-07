package org.roomguard.keypad;

import android.app.Activity;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Locale;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.regex.Matcher;
import java.util.regex.Pattern;

final class AppUpdater {
    static final String DIRECTORY = "updates";
    static final String APK_TYPE = "application/vnd.android.package-archive";
    static final long AUTO_CHECK_TICK = 60L * 60 * 1000;
    static final String ASSET = "roomguard-android.apk";
    private static final String API = "https://api.github.com/repos/" + ReleaseBuild.REPOSITORY + "/releases";
    private static final String DOWNLOAD = "https://github.com/" + ReleaseBuild.REPOSITORY + "/releases/download/";
    private static final long MAX_APK = 128L * 1024 * 1024;
    private static final long CHECK_INTERVAL = 24L * 60 * 60 * 1000;
    private static final String CACHE_KEY = "androidUpdateRelease";
    private static final String CHECK_TIME = "androidUpdateCheckedAt";
    private static final Pattern TAG = Pattern.compile("v(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)\\.(0|[1-9][0-9]*)(?:-beta\\.(0|[1-9][0-9]*))?");
    private static final Pattern CHECKSUM = Pattern.compile("sha256:[0-9a-fA-F]{64}");

    private final Activity activity;
    private final SharedPreferences preferences;
    private final Runnable changed;
    private final ExecutorService worker = Executors.newSingleThreadExecutor();
    private final Handler ui = new Handler(Looper.getMainLooper());
    private final PackageInfo installed;
    private final Version current;
    private Release available;
    private boolean closed, busy;
    private long nextAutoAttempt;
    private String status = "Check GitHub for a new version of RoomGuard.";

    AppUpdater(Activity activity, SharedPreferences preferences, Runnable changed) {
        this.activity = activity;
        this.preferences = preferences;
        this.changed = changed;
        try {
            installed = activity.getPackageManager().getPackageInfo(activity.getPackageName(), signingFlags());
        } catch (PackageManager.NameNotFoundException missing) {
            throw new IllegalStateException("Could not determine the installed RoomGuard version.", missing);
        }
        current = Version.parse("v" + installed.versionName);
        String saved = preferences.getString(CACHE_KEY, "");
        if (current != null && !saved.isEmpty()) {
            try {
                available = candidate(new JSONObject(saved), current);
                if (available != null) status = offerMessage();
            } catch (JSONException ignored) { }
        }
    }

    String versionLabel() {
        return "Version " + installed.versionName + (current != null && current.beta ? " · Beta" : " · Stable");
    }

    String entryLabel() { return available == null ? "Updates" : "Updates · " + available.version.label() + " available"; }
    boolean automatic() { return preferences.getBoolean("androidUpdateAutomatic", true); }
    boolean busy() { return busy; }
    boolean available() { return available != null; }
    String status() { return status; }

    boolean ready() {
        return available != null && file(available).isFile() && file(available).length() == available.size;
    }

    boolean needsPermission() {
        return Build.VERSION.SDK_INT >= 26 && !activity.getPackageManager().canRequestPackageInstalls();
    }

    void automatic(boolean enabled) {
        preferences.edit().putBoolean("androidUpdateAutomatic", enabled).apply();
        if (enabled) autoCheck();
    }

    void autoCheck() {
        long elapsed = SystemClock.elapsedRealtime();
        if (!automatic() || current == null || busy || elapsed < nextAutoAttempt) return;
        long now = System.currentTimeMillis();
        long last = preferences.getLong(CHECK_TIME, 0);
        if (last > now || now - last >= CHECK_INTERVAL) {
            nextAutoAttempt = elapsed + AUTO_CHECK_TICK;
            check();
        }
    }

    void check() {
        if (busy || closed) return;
        if (current == null) {
            report("Install an official RoomGuard build to use in-app updates.");
            return;
        }
        busy = true;
        report("Checking GitHub for updates…");
        worker.execute(() -> {
            try {
                Release found = fetchRelease();
                post(() -> {
                    available = found;
                    SharedPreferences.Editor edit = preferences.edit().putLong(CHECK_TIME, System.currentTimeMillis());
                    if (found == null) edit.remove(CACHE_KEY);
                    else edit.putString(CACHE_KEY, found.metadata);
                    edit.apply();
                    busy = false;
                    report(found == null ? "You’re up to date." : offerMessage());
                });
            } catch (IOException | JSONException error) {
                post(() -> {
                    busy = false;
                    report("Could not check for updates. Check your internet connection and try again.");
                });
            }
        });
    }

    void download() {
        if (busy || closed || available == null || ready()) return;
        Release release = available;
        busy = true;
        report("Downloading RoomGuard " + release.version.label() + "…");
        worker.execute(() -> {
            File staging = null;
            try {
                File directory = new File(activity.getCacheDir(), DIRECTORY);
                if (!directory.isDirectory() && !directory.mkdirs()) {
                    throw new IOException("Could not create the update folder.");
                }
                staging = File.createTempFile("download-", ".apk", directory);
                download(release, staging);
                verifyPackage(release, staging);
                if (Thread.currentThread().isInterrupted()) throw new IOException("Update canceled.");
                if (!staging.renameTo(file(release))) throw new IOException("Could not save the verified update.");
                File[] files = directory.listFiles();
                if (files != null) {
                    for (File old : files) {
                        if (old.getName().startsWith("roomguard-") && !old.equals(file(release))) old.delete();
                    }
                }
                post(() -> {
                    busy = false;
                    report(offerMessage());
                });
            } catch (IOException error) {
                post(() -> {
                    busy = false;
                    report(error.getMessage() == null ? "Could not download the update." : error.getMessage());
                });
            } finally {
                if (staging != null) staging.delete();
            }
        });
    }

    void install() {
        if (closed || busy || !ready()) return;
        try {
            if (needsPermission()) {
                activity.startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.fromParts("package", activity.getPackageName(), null)));
                return;
            }
            Uri apk = new Uri.Builder().scheme("content").authority(activity.getPackageName() + ".updates")
                .appendPath(file(available).getName()).build();
            Intent installer = new Intent(Intent.ACTION_VIEW).setDataAndType(apk, APK_TYPE)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
            activity.startActivity(installer);
        } catch (android.content.ActivityNotFoundException | SecurityException error) {
            report("Could not open Android’s installer. Check RoomGuard’s install permission in Android Settings.");
        }
    }

    void close() {
        closed = true;
        worker.shutdownNow();
        ui.removeCallbacksAndMessages(null);
    }

    private String offerMessage() {
        return "RoomGuard " + available.version.label() + (ready() ? " is downloaded and ready to install." : " is available.");
    }

    private void report(String text) {
        status = text;
        changed.run();
    }

    private void post(Runnable callback) {
        ui.post(() -> { if (!closed) callback.run(); });
    }

    private File file(Release release) {
        String digestSuffix = release.digest.isEmpty() ? "" : "-" + release.digest.substring("sha256:".length());
        return new File(new File(activity.getCacheDir(), DIRECTORY), "roomguard-" + release.version.label() + digestSuffix + ".apk");
    }

    private Release fetchRelease() throws IOException, JSONException {
        HttpURLConnection connection = connect(API + (current.beta ? "?per_page=100" : "/latest"), true);
        try (InputStream stream = connection.getInputStream()) {
            ByteArrayOutputStream body = new ByteArrayOutputStream();
            byte[] buffer = new byte[8192];
            int count;
            while ((count = stream.read(buffer)) != -1) {
                if (Thread.currentThread().isInterrupted()) throw new IOException("Update check canceled.");
                if (body.size() + count > 8 * 1024 * 1024) throw new IOException("Update response was too large.");
                body.write(buffer, 0, count);
            }
            String json = new String(body.toByteArray(), StandardCharsets.UTF_8);
            if (!current.beta) return candidate(new JSONObject(json), current);
            JSONArray releases = new JSONArray(json);
            Release latest = null;
            for (int i = 0; i < releases.length(); i++) {
                JSONObject item = releases.optJSONObject(i);
                if (item == null) continue;
                Release next = candidate(item, current);
                if (next != null && (latest == null || next.version.compareTo(latest.version) > 0)) latest = next;
            }
            return latest;
        } finally {
            connection.disconnect();
        }
    }

    static Release candidate(JSONObject release, Version current) {
        Version version = Version.parse(release.optString("tag_name"));
        if (version == null || release.optBoolean("draft") || release.optBoolean("prerelease") != version.beta
                || (version.beta && !current.beta) || version.compareTo(current) <= 0) return null;
        JSONArray assets = release.optJSONArray("assets");
        if (assets == null) return null;
        for (int i = 0; i < assets.length(); i++) {
            JSONObject asset = assets.optJSONObject(i);
            if (asset == null || !ASSET.equals(asset.optString("name"))
                    || !"uploaded".equals(asset.optString("state", "uploaded"))) continue;
            long size = asset.optLong("size");
            String digest = asset.isNull("digest") ? "" : asset.optString("digest");
            if (size <= 0 || size > MAX_APK || (!digest.isEmpty() && !CHECKSUM.matcher(digest).matches())) return null;
            return new Release(version, size, digest.toLowerCase(Locale.ROOT), release.toString());
        }
        return null;
    }

    private void download(Release release, File staging) throws IOException {
        HttpURLConnection connection = connect(DOWNLOAD + "v" + release.version.label() + "/" + ASSET, false);
        MessageDigest digest;
        try {
            digest = MessageDigest.getInstance("SHA-256");
        } catch (java.security.NoSuchAlgorithmException impossible) {
            connection.disconnect();
            throw new IOException("Could not verify the update.", impossible);
        }
        try (InputStream stream = connection.getInputStream(); FileOutputStream out = new FileOutputStream(staging)) {
            long total = 0;
            long last = SystemClock.elapsedRealtime();
            byte[] buffer = new byte[65536];
            int count;
            while ((count = stream.read(buffer)) != -1) {
                if (Thread.currentThread().isInterrupted()) throw new IOException("Update canceled.");
                total += count;
                if (total > release.size) throw new IOException("The download was larger than expected.");
                out.write(buffer, 0, count);
                digest.update(buffer, 0, count);
                long now = SystemClock.elapsedRealtime();
                if (now - last >= 250) {
                    long percent = total * 100 / release.size;
                    post(() -> report("Downloading RoomGuard " + release.version.label() + " · " + percent + "%"));
                    last = now;
                }
            }
            if (total != release.size) throw new IOException("The download ended early. Try again.");
            StringBuilder actual = new StringBuilder("sha256:");
            for (byte value : digest.digest()) {
                actual.append(Character.forDigit((value >> 4) & 15, 16)).append(Character.forDigit(value & 15, 16));
            }
            if (!release.digest.isEmpty() && !release.digest.contentEquals(actual)) {
                throw new IOException("The update checksum did not match. Download it again.");
            }
            out.getFD().sync();
        } finally {
            connection.disconnect();
        }
    }

    private void verifyPackage(Release release, File apk) throws IOException {
        PackageInfo archive;
        try {
            archive = activity.getPackageManager().getPackageArchiveInfo(apk.getPath(), signingFlags());
        } catch (RuntimeException error) {
            throw new IOException("Android could not read the downloaded APK.", error);
        }
        if (archive == null || !installed.packageName.equals(archive.packageName)
                || !release.version.label().equals(archive.versionName)
                || versionCode(archive) <= versionCode(installed)) {
            throw new IOException("The download is not an update for this RoomGuard installation.");
        }
        Set<Signature> signers = signers(archive);
        if (signers.isEmpty() || !signers.equals(signers(installed))) {
            throw new IOException("The APK’s signing certificate does not match this installation.");
        }
    }

    private static HttpURLConnection connect(String address, boolean api) throws IOException {
        URL url = new URL(address);
        for (int hop = 0; hop < 5; hop++) {
            String host = url.getHost();
            boolean allowed = api ? "api.github.com".equals(host) :
                ("github.com".equals(host) || "release-assets.githubusercontent.com".equals(host)
                    || "objects.githubusercontent.com".equals(host));
            if (!allowed || !"https".equals(url.getProtocol()) || url.getUserInfo() != null
                    || (url.getPort() != -1 && url.getPort() != 443)) {
                throw new IOException("The update server redirected outside GitHub.");
            }
            HttpURLConnection connection = (HttpURLConnection) url.openConnection();
            connection.setInstanceFollowRedirects(false);
            connection.setConnectTimeout(15000);
            connection.setReadTimeout(20000);
            connection.setRequestProperty("User-Agent", "RoomGuard-Android");
            connection.setRequestProperty("Accept-Encoding", "identity");
            if (api) connection.setRequestProperty("Accept", "application/vnd.github+json");
            int response;
            try {
                response = connection.getResponseCode();
            } catch (IOException error) {
                connection.disconnect();
                throw error;
            }
            if (response == 200) return connection;
            String location = connection.getHeaderField("Location");
            connection.disconnect();
            if (response < 300 || response > 399 || location == null) {
                throw new IOException("GitHub could not provide the update (HTTP " + response + ").");
            }
            url = new URL(url, location);
        }
        throw new IOException("Too many redirects while checking GitHub.");
    }

    private static int signingFlags() {
        return Build.VERSION.SDK_INT >= 28 ? PackageManager.GET_SIGNING_CERTIFICATES : PackageManager.GET_SIGNATURES;
    }

    private static Set<Signature> signers(PackageInfo info) {
        Signature[] certificates = Build.VERSION.SDK_INT >= 28
            ? (info.signingInfo == null ? null : info.signingInfo.getApkContentsSigners())
            : info.signatures;
        return certificates == null ? new HashSet<>() : new HashSet<>(Arrays.asList(certificates));
    }

    private static long versionCode(PackageInfo info) {
        return Build.VERSION.SDK_INT >= 28 ? info.getLongVersionCode() : info.versionCode;
    }

    static final class Version implements Comparable<Version> {
        final String name;
        private final int[] numbers;
        final boolean beta;

        private Version(String name, int[] numbers, boolean beta) {
            this.name = name;
            this.numbers = numbers;
            this.beta = beta;
        }

        static Version parse(String tag) {
            Matcher match = TAG.matcher(tag);
            if (!match.matches()) return null;
            try {
                boolean beta = match.group(4) != null;
                int[] numbers = new int[] { Integer.parseInt(match.group(1)), Integer.parseInt(match.group(2)),
                    Integer.parseInt(match.group(3)), beta ? Integer.parseInt(match.group(4)) : 0 };
                return new Version(tag.substring(1), numbers, beta);
            } catch (NumberFormatException invalid) {
                return null;
            }
        }

        @Override public int compareTo(Version other) {
            for (int i = 0; i < 3; i++) {
                int order = Integer.compare(numbers[i], other.numbers[i]);
                if (order != 0) return order;
            }
            if (beta != other.beta) return beta ? -1 : 1;
            return Integer.compare(numbers[3], other.numbers[3]);
        }

        String label() { return name; }
    }

    static final class Release {
        final Version version;
        final long size;
        final String digest, metadata;

        private Release(Version version, long size, String digest, String metadata) {
            this.version = version;
            this.size = size;
            this.digest = digest;
            this.metadata = metadata;
        }
    }
}
