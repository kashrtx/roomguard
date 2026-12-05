package org.roomguard.keypad;

import java.io.IOException;
import java.math.BigInteger;
import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.SecureRandom;
import java.util.Arrays;

/** Client for the RustCrypto SRP exchange on the desktop, bound to its TLS certificate. */
final class SrpPairing {
    private static final BigInteger N = new BigInteger(
        "ac6bdb41324a9a9bf166de5e1389582faf72b6651987ee07fc3192943db56050" +
        "a37329cbb4a099ed8193e0757767a13dd52312ab4b03310dcd7f48a9da04fd50" +
        "e8083969edb767b0cf6095179a163ab3661a05fbd5faaae82918a9962f0b93b8" +
        "55f97993ec975eeaa80d740adbf4ff747359d041d5c33ea71d281e446b14773b" +
        "ca97b43a23fb801676bd207a436c6481f1d2b9078717461a5b9d32e688f87748" +
        "544523b524b0d57d5ea77a2775d2ecfa032cfbdbf52fb3786160279004e57ae6" +
        "af874e7303ce53299ccc041c7bc308d82a5698f3a8d0c38271ae35f8e9dbfbb6" +
        "94b5c803d89f7ae435de236d525f54759b65e372fcd68ef20fa7111f9e4aff73", 16);
    private static final BigInteger G = BigInteger.valueOf(2);
    private final BigInteger secret;
    private final byte[] publicKey;
    private byte[] serverProof;

    SrpPairing() {
        byte[] exponent = new byte[32];
        new SecureRandom().nextBytes(exponent);
        secret = integer(exponent);
        publicKey = unsigned(G.modPow(secret, N));
    }

    String publicKey() { return encode(publicKey); }

    String proof(String code, String fingerprint, String serverPublic, String salt) throws Exception {
        if (serverPublic.length() < 2 || serverPublic.length() > 512 || serverPublic.startsWith("00")
                || !salt.matches("[0-9a-f]{32}")) throw new IOException("Invalid host pairing challenge.");
        byte[] b = decode(serverPublic);
        BigInteger publicB = integer(b);
        if (publicB.signum() == 0 || publicB.compareTo(N) >= 0) throw new IOException("Invalid host pairing key.");
        byte[] identity = ("RoomGuard pairing v2/" + fingerprint + ":" + code).getBytes(StandardCharsets.US_ASCII);
        BigInteger x = integer(hash(decode(salt), hash(identity)));
        BigInteger u = integer(hash(publicKey, b));
        byte[] padded = new byte[256];
        padded[255] = 2;
        BigInteger k = integer(hash(unsigned(N), padded));
        BigInteger base = publicB.subtract(k.multiply(G.modPow(x, N))).mod(N);
        if (base.signum() == 0) throw new IOException("Invalid host pairing key.");
        byte[] shared = unsigned(base.modPow(secret.add(u.multiply(x)), N));
        byte[] proof = hash(publicKey, b, shared);
        serverProof = hash(publicKey, proof, shared);
        return encode(proof);
    }

    void verify(String proof) throws IOException {
        if (serverProof == null || !proof.matches("[0-9a-f]{64}")
                || !MessageDigest.isEqual(serverProof, decode(proof)))
            throw new IOException("The host did not prove the pairing code.");
    }

    private static BigInteger integer(byte[] value) { return new BigInteger(1, value); }
    private static byte[] unsigned(BigInteger value) {
        byte[] bytes = value.toByteArray();
        return bytes.length > 1 && bytes[0] == 0 ? Arrays.copyOfRange(bytes, 1, bytes.length) : bytes;
    }
    private static byte[] hash(byte[]... fields) throws Exception {
        MessageDigest hash = MessageDigest.getInstance("SHA-256");
        for (byte[] field : fields) hash.update(field);
        return hash.digest();
    }
    static byte[] decode(String text) throws IOException {
        if (text.length() % 2 != 0 || !text.matches("[0-9a-f]+")) throw new IOException("Invalid pairing data.");
        byte[] result = new byte[text.length() / 2];
        for (int i = 0; i < result.length; i++)
            result[i] = (byte) Integer.parseInt(text.substring(i * 2, i * 2 + 2), 16);
        return result;
    }
    static String encode(byte[] bytes) {
        final char[] alphabet = "0123456789abcdef".toCharArray();
        char[] result = new char[bytes.length * 2];
        for (int i = 0; i < bytes.length; i++) {
            result[i*2] = alphabet[(bytes[i] & 255) >>> 4];
            result[i*2+1] = alphabet[bytes[i] & 15];
        }
        return new String(result);
    }
}
