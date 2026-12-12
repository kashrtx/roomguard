package org.roomguard.keypad;

import android.content.SharedPreferences;
import android.os.Handler;
import android.os.SystemClock;
import android.util.Log;
import org.json.JSONObject;
import org.json.JSONArray;

import java.io.BufferedInputStream;
import java.io.ByteArrayOutputStream;
import java.io.EOFException;
import java.io.IOException;
import java.io.OutputStream;
import java.net.DatagramPacket;
import java.net.DatagramSocket;
import java.net.InetAddress;
import java.net.InetSocketAddress;
import java.net.Socket;
import java.net.SocketTimeoutException;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.cert.CertificateException;
import java.security.cert.X509Certificate;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.List;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.atomic.AtomicInteger;
import javax.net.ssl.SSLContext;
import javax.net.ssl.SSLSocket;
import javax.net.ssl.TrustManager;
import javax.net.ssl.X509TrustManager;

final class LanClient {
    interface Listener {
        void changed();
        void joined();
        void error(String message);
    }
    interface Discovery { void found(List<Host> hosts); }
    static final class Host {
        final String name, address, fingerprint;
        Host(String name, String address, String fingerprint) {
            this.name = name; this.address = address; this.fingerprint = fingerprint;
        }
        @Override public String toString() { return name + "  ·  " + address; }
    }
    static final class State {
        final JSONObject panel;
        final long arrived, deadline;
        State(JSONObject panel, long arrived, long deadline) {
            this.panel = panel; this.arrived = arrived; this.deadline = deadline;
        }
        boolean fresh() { return SystemClock.elapsedRealtime() - arrived < 1700; }
    }
    private static final class Key {
        final int key;
        final long epoch, revision, at;
        Key(int key, JSONObject panel) {
            this.key = key; this.epoch = panel.optLong("epoch"); this.revision = panel.optLong("revision");
            this.at = SystemClock.elapsedRealtime();
        }
    }

    private static final int DISCOVERY = 37854;
    private static final int PANEL = 37855;
    private static final int TCP_TIMEOUT = 4500;
    private static final int SETUP_TIMEOUT = 14000;
    private static final int LIVE_TIMEOUT = 4800;
    private static final long POLL_INTERVAL = 110;
    private static final long FINAL_COUNTDOWN_POLL = 45;
    private static final long APPROVAL_TIME = 180000;
    private static final int MAX = 24 * 1024;
    private static final String KEY_ALIAS = "roomguard.lan.pairing";
    private final SharedPreferences preferences;
    private final Handler ui;
    private final Listener listener;
    private final ExecutorService worker = Executors.newSingleThreadExecutor();
    private final ArrayBlockingQueue<Key> keys = new ArrayBlockingQueue<>(24);
    private final Object pollWake = new Object();
    private final AtomicInteger generation = new AtomicInteger();
    private volatile Socket socket;
    private volatile State state;
    private volatile String message = "Choose a network host or use the standalone keypad.";
    private volatile boolean connecting;

    LanClient(SharedPreferences preferences, Handler ui, Listener listener) {
        this.preferences = preferences; this.ui = ui; this.listener = listener;
    }

    State state() { return state; }
    String message() { return message; }
    boolean pairing() { return connecting; }
    boolean paired() { return preferences.contains("pairing"); }
    boolean key(int value) {
        State current = state;
        if (current == null || !current.fresh() || !paired() || !keys.offer(new Key(value, current.panel))) return false;
        synchronized (pollWake) { pollWake.notifyAll(); }
        return true;
    }
    void start() {
        if (!paired()) return;
        int id = generation.incrementAndGet();
        worker.execute(() -> reconnect(id));
    }
    synchronized void stop() {
        generation.incrementAndGet();
        synchronized (pollWake) { pollWake.notifyAll(); }
        Socket old = socket;
        socket = null;
        if (old != null) {
            // A TLS close may write close_notify and must run off the UI thread.
            // Closing independently also unblocks a worker waiting for a reply.
            new Thread(() -> {
                try { old.close(); } catch (IOException ignored) { }
            }, "roomguard-lan-close").start();
        }
        keys.clear();
        State previous = state;
        if (previous != null) state = new State(previous.panel, -10000, -1);
        connecting = false;
    }
    void dispose() { stop(); worker.shutdownNow(); }
    void forget() {
        stop();
        preferences.edit().remove("pairing").apply();
        state = null;
        status("Choose a network host or use the standalone keypad.");
    }
    void cancelJoin() {
        if (!connecting) return;
        stop();
        status("Pairing canceled.");
        start();
    }

    void pair(String address, String link, String deviceName) {
        String code = link.trim().replace(" ", "");
        if (!code.matches("[0-9]{6}")) {
            ui.post(() -> listener.error("Enter the six digits shown on your RoomGuard host."));
            return;
        }
        stop();
        connecting = true;
        int id = generation.incrementAndGet();
        status("Contacting the host…");
        worker.execute(() -> {
            String stage = "connect";
            Wire wire = null;
            try {
                wire = connect(address, null, id);
                stage = "open the secure connection";
                String fingerprint = wire.fingerprint();
                SrpPairing srp = new SrpPairing();
                stage = "request the pairing challenge";
                JSONObject challenge = wire.call(new JSONObject().put("type", "pair_start").put("public", srp.publicKey()));
                expect(challenge, "pair_challenge", "Update your RoomGuard host for six-digit pairing.");
                stage = "check the host’s challenge";
                String proof = srp.proof(code, fingerprint, challenge.getString("public"), challenge.getString("salt"));
                stage = "send the pairing proof";
                JSONObject verified = wire.call(new JSONObject().put("type", "pair_proof").put("proof", proof)
                    .put("name", deviceName).put("camera", false));
                expect(verified, "pair_verified", "Check the pairing code and try again.");
                stage = "check the host’s proof";
                srp.verify(verified.getString("proof"));
                String ticket = verified.optString("ticket");
                boolean canResume = ticket.matches("[a-f0-9]{32}");
                stage = "receive approval";
                long end = SystemClock.elapsedRealtime() + APPROVAL_TIME;
                String next = "wait";
                JSONObject reply = null;
                status("Approve this keypad on your RoomGuard host.");
                while (live(id) && SystemClock.elapsedRealtime() < end) {
                    try {
                        if (wire == null) wire = connect(address, fingerprint, id);
                        JSONObject request = new JSONObject().put("type", next);
                        if (next.equals("resume")) request.put("ticket", ticket);
                        reply = wire.call(request);
                    } catch (IOException e) {
                        closeQuietly(wire);
                        wire = null;
                        if (!canResume || e instanceof PairingError || e instanceof javax.net.ssl.SSLHandshakeException) throw e;
                        next = "resume";
                        if (live(id)) status("Reconnecting to the host for approval…");
                        Thread.sleep(850);
                        continue;
                    }
                    if (!reply.optString("type").equals("pending")) break;
                    reply = null;
                    next = "wait";
                    if (live(id)) status("Approve this keypad on your RoomGuard host.");
                    Thread.sleep(550);
                }
                if (!live(id)) return;
                if (reply == null) throw new PairingError("Approval timed out. Generate a new code on the host.");
                expect(reply, "joined", "The host did not approve this keypad.");
                if (!fingerprint.equals(reply.optString("fingerprint")))
                    throw new PairingError("The approval came from a different host.");
                stage = "save the pairing";
                JSONObject credential = new JSONObject().put("fingerprint", fingerprint).put("address", address)
                    .put("device", reply.getString("device")).put("token", reply.getString("token"));
                synchronized (this) {
                    if (!live(id)) return;
                    save(credential);
                    connecting = false;
                    status("Pairing approved.");
                    ui.post(() -> { if (live(id)) listener.joined(); });
                }
            } catch (Exception e) {
                if (live(id)) {
                    connecting = false;
                    String detail = e instanceof PairingError ? e.getMessage() : pairingFailure(stage, e);
                    message = detail;
                    ui.post(() -> { if (live(id)) listener.error(detail); });
                }
            } finally {
                closeQuietly(wire);
            }
            if (live(id) && paired()) reconnect(id);
        });
    }

    void discover(String seeker, Discovery callback) {
        Thread thread = new Thread(() -> {
            List<Host> hosts = find(seeker);
            ui.post(() -> callback.found(hosts));
        }, "roomguard-discovery");
        thread.setDaemon(true);
        thread.start();
    }

    private void reconnect(int id) {
        JSONObject credential;
        try { credential = load(); }
        catch (Exception error) {
            if (live(id)) status("Saved pairing could not be opened. Forget it and pair again.");
            return;
        }
        if (credential == null) return;
        String address = credential.optString("address");
        String pin = credential.optString("fingerprint");
        while (live(id)) {
            try (Wire wire = connect(address, pin, id)) {
                JSONObject response = wire.call(new JSONObject().put("type", "login")
                    .put("device", credential.getString("device")).put("token", credential.getString("token")));
                if (!live(id)) return;
                if (response.optString("type").equals("error")) {
                    status(response.optString("message", "Pair this keypad again."));
                    return;
                }
                if (!response.optString("type").equals("ready")) throw new IOException("Host did not accept this keypad.");
                wire.socket.setSoTimeout(LIVE_TIMEOUT);
                status("Connected to RoomGuard");
                keys.clear();
                JSONObject panel = null;
                long revision = 0, epoch = 0;
                while (live(id)) {
                    long before = SystemClock.elapsedRealtime();
                    JSONArray pending = new JSONArray();
                    long inputEpoch = epoch, inputRevision = revision;
                    Key key;
                    while (pending.length() < 10 && (key = keys.peek()) != null) {
                        if (pending.length() != 0 && key.epoch != inputEpoch) break;
                        if (keys.poll() != key || before - key.at >= 650) continue;
                        if (pending.length() == 0) {
                            inputEpoch = key.epoch;
                            inputRevision = key.revision;
                        }
                        pending.put(key.key);
                    }
                    JSONObject reply = wire.call(new JSONObject().put("type", "poll").put("revision", inputRevision)
                        .put("epoch", inputEpoch).put("keys", pending).put("camera", JSONObject.NULL));
                    if (!live(id)) return;
                    if (reply.optString("type").equals("error")) {
                        status(reply.optString("message", "Keypad connection ended."));
                        return;
                    }
                    if (!reply.optString("type").equals("state")) throw new IOException("Invalid host update.");
                    long now = SystemClock.elapsedRealtime();
                    JSONObject next = reply.optJSONObject("panel");
                    if (next != null) panel = next;
                    long left = reply.optLong("remaining_ms", -1);
                    if (panel != null) {
                        revision = panel.optLong("revision");
                        epoch = panel.optLong("epoch");
                        // A retransmit can inflate the round trip before the host samples its clock.
                        long transit = Math.min(POLL_INTERVAL / 2, (now - before) / 2);
                        // Serialize publication with stop() so an old connection
                        // cannot restore a fresh panel after a pause or unpair.
                        synchronized (this) {
                            if (!live(id)) return;
                            state = new State(panel, now, left < 0 ? -1 : now + Math.max(0, left - transit));
                        }
                        if (next != null) ui.post(() -> { if (live(id)) listener.changed(); });
                    }
                    long interval = left > 0 && left <= 1000 ? FINAL_COUNTDOWN_POLL : POLL_INTERVAL;
                    synchronized (pollWake) {
                        while (live(id)) {
                            long until = now + (keys.isEmpty() ? interval : 30);
                            long wait = until - SystemClock.elapsedRealtime();
                            if (wait <= 0) break;
                            pollWake.wait(wait);
                        }
                    }
                }
            } catch (Exception e) {
                synchronized (this) {
                    if (!live(id)) return;
                    keys.clear();
                    State previous = state;
                    if (previous != null) state = new State(previous.panel, -10000, -1);
                    status("Host disconnected · reconnecting");
                }
                for (Host host : find(null)) {
                    if (pin.equals(host.fingerprint)) { address = host.address; break; }
                }
                try { Thread.sleep(1100); } catch (InterruptedException stop) { return; }
            }
        }
    }

    private boolean live(int id) { return generation.get() == id; }
    private void status(String text) { message = text; ui.post(listener::changed); }
    private static final class PairingError extends IOException {
        PairingError(String message) { super(message); }
    }

    private static void expect(JSONObject reply, String type, String fallback) throws PairingError {
        if (!reply.optString("type").equals(type)) throw new PairingError(reply.optString("message", fallback));
    }

    private static String pairingFailure(String stage, Exception error) {
        if (stage.equals("save the pairing")) return "This device couldn't save the pairing. Check its storage and try again.";
        Log.w("RoomGuardLAN", "Pairing stopped while trying to " + stage + " (" + error.getClass().getSimpleName() + ")");
        if (stage.equals("connect")) {
            return error instanceof javax.net.ssl.SSLException
                ? "The host answered but could not open a secure connection. Check the host’s RoomGuard version."
                : "Couldn't open a connection to the host. Check its address and allow RoomGuard through the host firewall.";
        }
        if (stage.equals("check the host’s proof") || stage.equals("check the host’s challenge"))
            return "RoomGuard could not verify the host’s response. Check the host’s version and generate a fresh code.";
        String detail = error instanceof SocketTimeoutException ? "The host timed out" : "The connection ended";
        return detail + " while trying to " + stage + ". On Windows or macOS, update the host to beta.4 or newer.";
    }

    private static void closeQuietly(Wire wire) {
        if (wire != null) try { wire.close(); } catch (IOException ignored) { }
    }

    private Wire connect(String address, String pin, int id) throws Exception {
        if (!live(id)) throw new IOException("Connection canceled.");
        InetAddress ip = localAddress(address);
        TrustManager[] pinned = { new X509TrustManager() {
            @Override public X509Certificate[] getAcceptedIssuers() { return new X509Certificate[0]; }
            @Override public void checkClientTrusted(X509Certificate[] cert, String auth) throws CertificateException {
                throw new CertificateException("Client certificates are not used.");
            }
            @Override public void checkServerTrusted(X509Certificate[] cert, String auth) throws CertificateException {
                try {
                    if (cert.length == 0) throw new CertificateException("Host certificate is missing.");
                    if (pin != null && !MessageDigest.isEqual(SrpPairing.decode(fingerprint(cert[0])), SrpPairing.decode(pin))) {
                        throw new CertificateException("The saved host identity does not match.");
                    }
                } catch (Exception error) {
                    throw new CertificateException(error);
                }
            }
        } };
        SSLContext context = SSLContext.getInstance("TLS");
        context.init(null, pinned, null);
        SSLSocket secure = (SSLSocket) context.getSocketFactory().createSocket();
        synchronized (this) {
            if (!live(id)) {
                secure.close();
                throw new IOException("Connection canceled.");
            }
            socket = secure;
        }
        try {
            secure.setTcpNoDelay(true);
            secure.setSoTimeout(SETUP_TIMEOUT);
            secure.connect(new InetSocketAddress(ip, PANEL), TCP_TIMEOUT);
            if (!live(id)) throw new IOException("Connection canceled.");
            secure.startHandshake();
            return new Wire(secure);
        } catch (Exception error) {
            secure.close();
            throw error;
        }
    }

    private static InetAddress localAddress(String address) throws Exception {
        String value = address.trim();
        if (!value.matches("(?:[0-9]{1,3}\\.){3}[0-9]{1,3}"))
            throw new PairingError("Enter the host’s local IPv4 address.");
        InetAddress ip = InetAddress.getByName(value);
        if (!ip.isSiteLocalAddress() && !ip.isLinkLocalAddress() && !ip.isLoopbackAddress())
            throw new PairingError("The host must be on your local network.");
        return ip;
    }
    private static List<Host> find(String seeker) {
        List<Host> found = new ArrayList<>();
        try (DatagramSocket socket = new DatagramSocket()) {
            socket.setBroadcast(true);
            socket.setSoTimeout(130);
            byte[] query = "RoomGuard discover 1".getBytes(StandardCharsets.US_ASCII);
            byte[] beacon = seeker == null ? null : ("RoomGuard seeking 1 " + seeker.trim())
                .getBytes(StandardCharsets.UTF_8);
            HashSet<InetAddress> broadcasts = new HashSet<>();
            broadcasts.add(InetAddress.getByName("255.255.255.255"));
            java.util.Enumeration<java.net.NetworkInterface> interfaces = java.net.NetworkInterface.getNetworkInterfaces();
            if (interfaces != null) while (interfaces.hasMoreElements()) {
                java.net.NetworkInterface network = interfaces.nextElement();
                if (!network.isUp() || network.isLoopback()) continue;
                for (java.net.InterfaceAddress address : network.getInterfaceAddresses()) {
                    if (address.getBroadcast() != null) broadcasts.add(address.getBroadcast());
                }
            }
            for (InetAddress broadcast : broadcasts) {
                try {
                    socket.send(new DatagramPacket(query, query.length, broadcast, DISCOVERY));
                    if (beacon != null) socket.send(new DatagramPacket(beacon, beacon.length, broadcast, DISCOVERY));
                }
                catch (IOException ignored) { }
            }
            long end = SystemClock.elapsedRealtime() + 850;
            HashSet<String> seen = new HashSet<>();
            while (SystemClock.elapsedRealtime() < end && found.size() < 20) {
                byte[] body = new byte[512];
                DatagramPacket packet = new DatagramPacket(body, body.length);
                try {
                    socket.receive(packet);
                    InetAddress from = packet.getAddress();
                    if (packet.getPort() != DISCOVERY || (!from.isSiteLocalAddress() && !from.isLinkLocalAddress())) continue;
                    JSONObject response = new JSONObject(new String(body, 0, packet.getLength(), StandardCharsets.UTF_8));
                    String address = packet.getAddress().getHostAddress();
                    String pin = response.optString("fingerprint");
                    if (pin.matches("[a-f0-9]{32}") && seen.add(address + pin)) {
                        String label = response.optString("name", "RoomGuard");
                        found.add(new Host(label.substring(0, Math.min(label.length(), 40)), address, pin));
                    }
                } catch (Exception ignored) { }
            }
        } catch (IOException ignored) { }
        return found;
    }

    private void save(JSONObject credential) throws Exception {
        if (!preferences.edit().putString("pairing", SecretStore.encrypt(KEY_ALIAS, credential.toString())).commit()) {
            throw new IOException("Pairing could not be saved on this device.");
        }
    }

    private JSONObject load() throws Exception {
        String actor = preferences.getString("pairing", null);
        return actor == null ? null : new JSONObject(SecretStore.decrypt(KEY_ALIAS, actor));
    }

    private static String fingerprint(java.security.cert.Certificate certificate) throws Exception {
        byte[] digest = MessageDigest.getInstance("SHA-256").digest(certificate.getEncoded());
        return SrpPairing.encode(Arrays.copyOf(digest, 16));
    }

    private static final class Wire implements AutoCloseable {
        final SSLSocket socket;
        final BufferedInputStream input;
        Wire(SSLSocket socket) throws IOException {
            this.socket = socket;
            input = new BufferedInputStream(socket.getInputStream());
        }
        String fingerprint() throws Exception {
            return LanClient.fingerprint(socket.getSession().getPeerCertificates()[0]);
        }
        JSONObject call(JSONObject message) throws Exception {
            byte[] data = message.toString().getBytes(StandardCharsets.UTF_8);
            if (data.length >= MAX) throw new IOException("Network update is too large.");
            byte[] frame = Arrays.copyOf(data, data.length + 1);
            frame[data.length] = '\n';
            OutputStream out = socket.getOutputStream();
            out.write(frame);
            out.flush();
            ByteArrayOutputStream line = new ByteArrayOutputStream();
            for (int i = 0; i < MAX; i++) {
                int next = input.read();
                if (next < 0) throw new EOFException("Host closed the network message.");
                if (next == '\n') return new JSONObject(line.toString("UTF-8"));
                line.write(next);
            }
            throw new IOException("Host update exceeded the allowed size.");
        }
        @Override public void close() throws IOException { socket.close(); }
    }
}
