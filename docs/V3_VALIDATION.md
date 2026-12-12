# RoomGuard 3.0.0 verification

Use a separate test profile and the [Home Assistant lab](HOME_ASSISTANT_WINDOWS.md). Use the lab toggle for output tests. Leave live sirens and monitored panels disconnected during these checks.

## Repeatable checks

Run from the repository root with the desktop and Android build dependencies installed. The network tests use loopback sockets. Run the desktop tests against a disposable data directory.

```sh
ROOMGUARD_DATA_DIR="$(mktemp -d)" cargo test --locked --bin roomguard -- --include-ignored
cargo test --locked --manifest-path android/native/Cargo.toml
python3 tools/release_notes.py 3.0.0
python3 android/check-keypad-assets.py dist/roomguard-android.apk
```

The APK check reads the packaged files. It verifies 20 panel layouts, both image layers, key IDs, hit rectangles, menu targets and the LCD font. Run it again after signing. It cannot measure real touch latency or judge text readability.

## Local results for this revision

The Linux build passed 166 desktop tests, including loopback network tests. Five Android native tests passed on the Linux host. The unsigned APK passed the layout, archive and 16 KB alignment checks. All 20 Java native method names were present in the arm64-v8a, armeabi-v7a and x86_64 libraries.

An isolated egui benchmark measured CPU time to submit and tessellate the LCD dots. Each run discarded the first frame and measured 120 frames with one quarter of dots lit and shadowed. The table gives the median of three run medians. It excludes GPU presentation, the rest of the interface, camera processing and network latency.

| Dot grid | Previous painter | Batched painter |
| --- | ---: | ---: |
| LCD, 1,280 dots | 1.725 ms | 0.156 ms |
| Voice, 1,120 dots | 0.426 ms | 0.136 ms |

The device checks below remain open. The local build environment had no Android emulator acceleration, physical audio hardware or live home installation.

## Desktop and tablet acceptance checks

| Exercise | Expected result |
| --- | --- |
| Upgrade an isolated copy of a 2.4.6 profile. Restart twice. | Panel choice, pairing, code, zone assignments and audio destinations persist. No fresh setup wizard appears. |
| Try the Classic, LCD and Voice panels at 100%, 125% and 150% desktop scaling. Switch lighting and flip covers. | Legends remain legible. Closed covers block hidden keys. LCD pixels and LED spill stay inside their intended areas. |
| Start a camera zone drag, press Escape and release the mouse. Repeat for an ignored area. | No rectangle is saved. The panel receives no pound key. |
| Pair Android and desktop. Enter a code with alternating thumbs, then tap STAY twice on Voice. | Both panels show NIGHT-STAY. A second finger never completes an emergency hold. |
| Set different exit delays on the host and the lab panel. Enter the disarm code across the countdown boundary. | Displays follow the authoritative host. The linked panel must confirm arming. A single code entered across the transition is accepted. |
| Disconnect the host while counting down, reconnect, then pause and resume the tablet. | Offline status replaces the countdown. Old replies and historical sounds do not replay. A fresh snapshot restores live status. |
| On the local Voice keypad, record several seconds with `# 0 1`, stop with `1`, then play with `# 0 3`. | The full message plays. Repeat at low and high volume. Verify speaker output on real hardware. |
| Start a timed lab output test and interrupt the connection until the timer expires. Reconnect without closing the host. | The host requests OFF for the expired test. An independent lab output remains unchanged. A local alarm still in progress requests ON for a linked output that is off. |
| Run wall mode overnight with day/night switching and pixel shift. Compare battery drain and temperature with the same device on 2.4.6. | No frozen keypad, stuck indicator or stale audio after wake. Record device model, OS version and battery use. |

Run the existing Android emulator and paired LAN smoke jobs on a KVM-enabled runner before publishing. Verify the signed package upgrades the existing installation in place. An unsigned build cannot verify that upgrade.
