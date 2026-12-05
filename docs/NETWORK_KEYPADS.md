# Network keypads

Use one desktop as your RoomGuard host. All paired keypads use that host's active model, alarm state, entry and exit delays, and zones. The host remains the panel when a keypad goes offline.

## Set up the host

1. On the desktop that will stay powered on, open **Settings → Network**, select **Host**, enter a device name, and apply and restart.
2. Open **Settings → Network → Create link code**. Each code expires after three minutes and is used by one pairing request.
3. Join from the other device and approve the matching device name and local address. This also shows whether the device requested camera sharing. You can revoke access from the same screen.
4. If your firewall asks, allow RoomGuard on your private network. Discovery uses IPv4 UDP port 37854 and encrypted keypad traffic uses TCP port 37855. Keep both ports on the LAN.

## Join from another device

- On a desktop, choose **Keypad** under **Settings → Network** and apply and restart. Discover the host, enter its local IPv4 address if needed, paste the link code, and request approval.
- On Android 6.0 or later, install the signed release APK and open **Settings → Join a RoomGuard host**. The **Zones** drawer shows the host’s sensor status. **Play siren on this device** is off initially. The keypad’s sounder still follows the host, and the device can keep its screen awake if you choose.
- Android also has a standalone practice keypad with configurable model, code, delays, and simulated zones. Real sensor and Home Assistant settings are on the desktop host.

On a network keypad, PC1550 and PC1832 use the host code to arm or disarm. VISTA uses the code followed by **OFF**, **AWAY**, **STAY**, **MAX**, or **INSTANT**. Emergency keys require a hold and release. The **Zones** drawer or sidebar shows faults and bypassed zones. Use the host keypad for installer menus, user codes, and zone configuration.

## Add a satellite webcam

1. On the satellite desktop, enable **Share this webcam as a motion sensor** before requesting approval.
2. Select **Camera** to turn on and set up its webcam. Run room calibration with the room clear.
3. On the host, open **Approved devices** while disarmed and choose a spare motion zone for the device. Set the zone type in **Settings → Panel**. A Home Assistant binding or the host’s webcam keeps priority for its own zone.
4. Walk through the satellite’s camera view and check that only its assigned host zone opens. If the camera disconnects or is covered, RoomGuard shows a network-camera trouble. The satellite sends motion state, so phone evidence for a satellite-camera event lacks a camera clip.

## How the connection works

The link code pins the host’s TLS certificate and contains a one-use invitation. Discovery advertises the host name and address. Approving issues a separate credential to each device. A device’s credentials can be revoked without changing the alarm PIN. Devices use the host’s countdown deadline and clear unsent input on disconnect.

The first release uses one designated host. If it goes offline, the other keypads show their last known state and do not take over. Home Assistant and its watchdog can run on a separate device if you want a missed-check-in alert.

## Build Android

Install Android SDK platform 35 and build-tools 35.0.0. Run `android/build-apk.sh` with `ANDROID_HOME` pointing to your SDK. To create a distributable APK, provide the same release keystore on each version through `ROOMGUARD_ANDROID_KEYSTORE` and `ROOMGUARD_ANDROID_PASS_FILE`. The signing alias is `roomguard`. Keep your signing key separate from the repository.
