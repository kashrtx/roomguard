# Network keypads

Use one desktop as your RoomGuard host. All paired keypads use that host's active model, alarm state, entry and exit delays, and zones. The host remains the panel when a keypad goes offline.

## Set up the host

1. On the desktop that will stay powered on, open **Settings → Network**, select **Host**, enter a device name, and apply and restart.
2. Open **Settings → Network → Generate pairing code**. The six digits expire after three minutes or five attempts and can approve one device.
3. Open the join screen on the other device. Keypads currently sending discovery requests appear under **Looking for a host**. Enter the code on the keypad, then approve the matching name and local address after it requests approval. The request also shows whether the device wants to share its camera. You can revoke access under **Approved devices**.
4. If Windows Firewall asks, allow RoomGuard on **Private networks**. If discovery is missing, enter the desktop IPv4 address listed in Network settings. Both devices must be able to reach each other, so a guest Wi-Fi network with client isolation can block pairing even with a manual address. Discovery uses IPv4 UDP port 37854 and encrypted keypad traffic uses TCP port 37855. Keep both ports on the LAN.

## Join from another device

- On a desktop, choose **Keypad** under **Settings → Network** and apply and restart. Discover the host, enter its local IPv4 address if needed, enter the six-digit code, and request approval.
- On Android 6.0 or later, install the signed release APK and open **Settings → Join a RoomGuard host**. Select the host and type the six digits shown on the PC. A manual IPv4 address is available if your router blocks discovery. The **Zones** drawer shows the host’s sensor status. **Play siren on this device** is off initially. The keypad’s sounder and voice still follow the host, and the device can keep its screen awake if you choose. The app requests microphone access only when you start a Vista voice memo in practice mode.
- In Android practice mode, **LED**, **LCD**, and **Voice** select the exact desktop faces and shared panel firmware. Installer programming and timing use the original keypad commands in practice mode. A paired keypad takes its model from the host. Real sensor and Home Assistant settings are on the desktop host.

On a network keypad, PC1550 and PC1832 use the host code to arm or disarm. Use **`*9` + code** to arm without entry delay, **`*0`** for quick arm or quick exit when enabled, and **`*1`** to reactivate interior zones while armed in Stay. VISTA uses the code followed by **OFF**, **AWAY**, **STAY**, **MAX**, **INSTANT**, or **CHIME**. Press **`# 0 *`** for voice status outside exit delay.

After a VISTA alarm, use **code + OFF (1)** to silence and disarm. The keypads show **Disarmed · Alarm memory** until you enter **code + OFF (1)** again. You can enter the second command immediately. If the host restarts between commands, it restores the alarm memory for you to clear.

Emergency keys require a hold and release. The **Zones** drawer or sidebar shows faults and bypassed zones. Use the host keypad for installer menus, user codes, and zone configuration.

If an Android keypad finds the host but disconnects during verification on Windows or macOS, check the desktop version under **Settings → About** and update to **2.4.1** or newer.

## Connect Android directly to Home Assistant

Open **Settings → Home Assistant → Connect Home Assistant**. Enter the server URL and a long-lived access token from your Home Assistant profile. Use HTTPS when connecting outside your local network. RoomGuard stores the token in encrypted device storage.

- Choose an existing **Alarm panel** and optionally select binary sensors for the **Zones** drawer. Home Assistant supplies alarm state and sensor readings.
- Enable **Allow arm and disarm from this keypad** to control the selected alarm. Set the RoomGuard access code under **Change keypad access code**. If the Home Assistant alarm needs a different PIN, enter it under **Edit server and credentials**. RoomGuard sends the chosen arm or disarm command to the selected Home Assistant alarm entity.
- Each Android keypad uses one connection at a time. Use **Return to host keypad** to go back to a paired desktop, or select **Use practice keypad** for the local practice panel.

## Mount an Android keypad

Open **Settings → Wall Keypad mode**. The display shows the keypad by itself on a pure black background. Hold the LCD or indicator lights, or press Android Back, to open the temporary controls for models, cover, zones, and settings. In practice mode you can switch between the three faces. A paired device uses the host's active model.

- **Lighting** offers Day, Night, or Auto. Auto uses the tablet's ambient light sensor when it supplies a usable reading. Otherwise it uses Night from 8 PM to 8 AM local time.
- **Black screen** defaults to two minutes. The display first dims, then goes completely black while keypad sounds and host sync continue. Tap once to wake. Entry delay or a new alarm also wakes the display.
- **Shift keypad slightly while idle** moves the panel and its touch targets together. The shift and black timeout reduce how long the same pixels stay lit. Display wear still depends on the hardware and brightness.

### Keep the keypad open while armed

The Android keypad blocks Back from leaving RoomGuard and locks settings and panel switching during the exit countdown, while armed, and during an active alarm. You can still use the keypad and view zones. Disarm or clear the active alarm to regain access. If the host or Home Assistant disconnects, RoomGuard holds its last known armed lock until it can confirm the panel's state.

- **Personal phone or tablet.** For extra protection from Home or Recents, search Android Settings for **App pinning** or **Screen pinning**. Enable the option that requires your device PIN to unpin. Open RoomGuard, go to Recents, tap its app icon, and choose **Pin**. Android manages this pin separately, so you unpin manually.
- **Managed wall tablet.** In your device management tool, allow `org.roomguard.keypad` to use Android Lock Task and keep Home and Overview disabled in the policy. Open RoomGuard while disarmed and test an arm/disarm cycle. RoomGuard starts and ends its kiosk session with the alarm state. Use your management tool to recover the tablet if the panel stays unreachable.

## Add a satellite webcam

1. On the satellite desktop, enable **Share this webcam as a motion sensor** before requesting approval.
2. Select **Camera** to turn on and set up its webcam. Run room calibration with the room clear.
3. On the host, open **Approved devices** while disarmed and choose a spare motion zone for the device. Set the zone type in **Settings → Panel**. A Home Assistant binding or the host’s webcam keeps priority for its own zone.
4. Walk through the satellite’s camera view and check that only its assigned host zone opens. If the camera disconnects or is covered, RoomGuard shows a network-camera trouble. The satellite sends motion state, so phone evidence for a satellite-camera event lacks a camera clip.

## How the connection works

The keypad proves the six-digit code through SRP without transmitting the code. It also verifies that the host knows the code before trusting the host’s TLS certificate. The host uses a temporary, single-use invitation. Discovery shows host and seeker names with local addresses. These announcements are only hints. Approving issues a separate credential to each device. Updated keypads can resume a verified approval briefly after a network interruption. If a code has expired, been used, or exhausted its attempts, generate a fresh one. A device’s credentials can be revoked without changing the alarm PIN. Devices use the host’s countdown deadline and clear unsent input on disconnect.

The first release uses one designated host. If it goes offline, the other keypads show their last known state and do not take over. Home Assistant and its watchdog can run on a separate device if you want a missed-check-in alert.

## Build Android

Install Android SDK platform 35, build-tools 35.0.0, and NDK 27.2.12479018. Install the Rust targets with `rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android`. Run `android/build-apk.sh` with `ANDROID_HOME` pointing to your SDK. To create a distributable APK, provide the same release keystore on each version through `ROOMGUARD_ANDROID_KEYSTORE` and `ROOMGUARD_ANDROID_PASS_FILE`. The signing alias is `roomguard`. Keep your signing key separate from the repository. Before tagging a GitHub release, put the signed APK at the root of the dedicated `release-assets/<version>` branch. CI verifies its signer, version and runtime behavior before publishing. To refresh the mobile artwork from the desktop painters, run `roomguard --export-keypads <folder>` and then `python3 android/render-keypad-assets.py <folder>`.

For the black wall variants, run the desktop export with `ROOMGUARD_KEYPAD_EXPORT=wall-day` or `ROOMGUARD_KEYPAD_EXPORT=wall-night`, then pass the same value with `--theme` to `android/render-keypad-assets.py`.
