# Beginner's Step-by-Step Guide: Home Assistant + RoomGuard (Windows)

This guide walks you through everything from scratch, click by click. By the end, you will have:
- Home Assistant running on your Windows PC (or your existing Home Assistant box)
- Live virtual sensors (door, motion, temperature) triggering RoomGuard zones
- A live two-way alarm panel where arming or disarming in **either** RoomGuard or Home Assistant controls the other one automatically

If you already have Home Assistant, start at [Step 2](#step-2-create-a-long-lived-access-token-and-connect-roomguard). The virtual lab in Steps 3–8 is optional when your real sensors or alarm panel already appear in Home Assistant.

- [Plan your home setup](#plan-your-home-setup) for a wall tablet, always-on host, and separate siren.
- [Use an existing EnvisaLink panel](#use-an-existing-envisalink-panel) to bring the physical keypad and zones into RoomGuard.
- [Set up Reolink and Cast alarm audio](#set-up-reolink-and-cast-alarm-audio) for the Home Hub, Nest Mini, and other compatible speakers.

---

## Step 1: Set Up Home Assistant OS in a Virtual Machine (Windows)

You can run a full copy of Home Assistant for free inside VirtualBox (or VMware) on your Windows computer.

1. Download the **Home Assistant OS image for VirtualBox (`.vdi.zip`)** from the official [Home Assistant Windows installation page](https://www.home-assistant.io/installation/windows/).
2. **Unzip the downloaded file** so you have the `.vdi` file (for example `haos_ova-14.2.vdi`). Put it in a folder you will not accidentally delete, like `Documents\HomeAssistantVM\`.
3. Open **VirtualBox** and click **New**:
   - **Name:** `HomeAssistant`
   - **Type:** `Linux`
   - **Version:** `Linux 2.6 / 3.x / 4.x / 5.x / 6.x (64-bit)` (or `Other Linux (64-bit)`)
   - **Hardware:** Give it at least **2048 MB RAM** and **2 CPUs**, and check **Enable EFI (special OSes only)**.
4. **IMPORTANT: Use the downloaded disk image (do NOT boot an empty disk!).**
   - On the **Hard Disk** screen of the wizard, pick **Use an Existing Virtual Hard Disk File**, click the folder icon, and choose the `.vdi` file you unzipped in step 2.
   - *Already created the VM with a blank disk by mistake?* Open **VM Settings -> Storage**, remove the empty `.vdi`, click **Add Hard Disk -> Add**, and pick the unzipped Home Assistant `.vdi` file (or copy the downloaded `.vdi` into your VM's folder and replace the blank disk file).
5. Open **VM Settings -> Network -> Adapter 1**:
   - Check **Enable Network Adapter**.
   - Set **Attached to:** **Bridged Adapter**.
   - Under **Name**, pick the actual Wi-Fi or Ethernet card your Windows PC uses for internet.
6. Click **Start** to boot the VM. Wait 1 to 2 minutes while it boots.
   - When it finishes, the black VM window shows the **Home Assistant** banner and an IP address like `http://192.168.1.45:8123`.
7. In Chrome or Edge on Windows, open `http://homeassistant.local:8123`.
   - If that does not load, type the exact IP address shown on the VM screen (for example `http://10.0.1.45:8123`).
   - Follow the on-screen wizard to create your Home Assistant username and password.

---

## Step 2: Create a Long-Lived Access Token and Connect RoomGuard

1. In Home Assistant, click **your name / initials** at the very bottom-left corner of the sidebar.
2. Click the **Security** tab at the top of your profile page.
3. Scroll all the way to the bottom to **Long-lived access tokens**.
4. Click **Create token**, type `RoomGuard`, and click **OK**.
5. **Copy the long token immediately** (Home Assistant only shows it once).
6. Open **RoomGuard**, click the gear icon (**Settings**), and pick **Home Assistant** in the left menu.
7. Expand **Connection** and fill in:
   - **Home Assistant URL:** `http://homeassistant.local:8123` (or your `http://192.168.x.x:8123` IP address, with no slash at the end).
   - **Long-lived access token:** paste the token you just copied.
8. Click **Connect**.
9. Look at the status card at the top of the Home Assistant tab:
   - **Spinning blue ring (`Connecting...`):** RoomGuard is signing in and loading your entities.
   - **Green checkmark (`Connected`):** Everything is live! You will see how many entities are connected.
   - **Red X (`Disconnected`):** RoomGuard lost the connection (or you clicked **Disconnect**). If the VM pauses or Wi-Fi drops, RoomGuard detects it automatically within seconds and retries on its own.
10. *(Optional)* Uncheck **Use webcam** right below Connection if you want to test purely with Home Assistant sensors first.

---

## Step 3: Install the File Editor App in Home Assistant

To add the test lab sensors and virtual test alarm panel, you need a quick way to edit two YAML files inside Home Assistant.

1. In Home Assistant, click **Settings** (bottom-left gear icon).
2. Click **Apps** (in older Home Assistant versions, this is called **Add-ons**).
3. Click the **Add-on Store / Install app** button at the bottom-right, search for **File editor**, and click **Install**.
4. Once installed, turn on **Start on boot** (and optionally **Show in sidebar**), then click **Start**.
5. Click **Open Web UI**.

---

## Step 4: Turn On the `packages` Folder in `configuration.yaml`

1. Inside **File editor**, click the **folder icon** at the top-left to open the file browser. You should see `/homeassistant/`.
2. Click **`configuration.yaml`** to open it.
3. Add these exact two lines to the file (use **2 spaces** before `packages:`, never the Tab key):

   ```yaml
   homeassistant:
     packages: !include_dir_named packages
   ```

   *(If your `configuration.yaml` already has a `homeassistant:` line, do not add a second one. Just place `  packages: !include_dir_named packages` directly underneath the existing `homeassistant:` line.)*
4. Click the red **Save** icon (top-right). Make sure the green checkmark appears in the editor bar (meaning your YAML syntax is valid).

---

## Step 5: Create the `packages` Folder and Add `roomguard_lab.yaml`

1. Click the **folder icon** (top-left of File editor) so you are looking at the `/homeassistant/` folder list again.
2. Click the **New Folder** icon at the top of the left sidebar, name it **`packages`** (all lowercase), and click **OK**.
3. Click into the new **`packages`** folder. The path at the top of the sidebar should say `/homeassistant/packages/`.
4. Now add [`roomguard_lab.yaml`](roomguard_lab.yaml) into `/homeassistant/packages/`:
   - **Option A (Upload):** Click the **Upload** icon in the sidebar and pick `docs/roomguard_lab.yaml` from your RoomGuard folder.
   - **Option B (Create & Paste):** Click the **New File** icon, name it **`roomguard_lab.yaml`** (MUST use an **underscore `_`**, NEVER a hyphen `-` or Home Assistant will fail config check!), open it, paste the full contents of [`docs/roomguard_lab.yaml`](roomguard_lab.yaml), and click **Save**.

---

## Step 6: Check Your Configuration and Restart Home Assistant

1. In Home Assistant, open **Developer tools -> YAML** (or **Settings -> System -> Check configuration** / **Tools -> YAML**).
2. Click **Check configuration**. Wait for the green message: **Configuration will not prevent Home Assistant from starting!**
   - If you get a slug/package naming error, double-check that the file inside `/homeassistant/packages/` is named `roomguard_lab.yaml` with an **underscore `_`**, not a hyphen `-`.
3. Click **Restart** -> **Restart Home Assistant**. Wait about 30 seconds.
4. Watch RoomGuard while Home Assistant restarts: RoomGuard's status card will flip to the **red X (`Disconnected`)**, then automatically reconnect and return to the **green checkmark (`Connected`)**!

---

## Step 7: Test Virtual Wireless Sensors (Door, Motion & Temperature)

1. In Home Assistant, go to **Settings -> Devices & services**, then click the **Helpers** tab at the top.
2. You will now see all 6 lab entities ready to click:
   - **Lab door open** (`input_boolean.roomguard_lab_door`) -> flips **RoomGuard Test Door** (`binary_sensor.roomguard_test_door`)
   - **Lab motion detected** (`input_boolean.roomguard_lab_motion`) -> flips **RoomGuard Test Motion** (`binary_sensor.roomguard_test_motion`)
   - **Lab temperature** (`input_number.roomguard_lab_temperature`)
   - **RoomGuard Test Panel** (`alarm_control_panel.roomguard_test_panel`)
3. In RoomGuard, open **Settings -> Home Assistant** and scroll down to **Wireless sensors -> Zones**:
   - Assign each sensor using the table below (RoomGuard fills in the recommended rule, zone name, and zone type automatically when you select a sensor!):

   | Control to flip in Home Assistant Helpers | Sensor to pick in RoomGuard | Rule | Recommended Zone |
   | --- | --- | --- | --- |
   | **Lab door open** | **RoomGuard Test Door** (`binary_sensor.roomguard_test_door`) | `Is` `on` | `01 · Room Doorway` |
   | **Lab motion detected** | **RoomGuard Test Motion** (`binary_sensor.roomguard_test_motion`) | `Is` `on` | `02 · Room Motion` |
   | **Lab temperature** | **Lab temperature** (`input_number.roomguard_lab_temperature`) | `Above` `28` | `03 · Window` |

   - **Adding more zones (Zones 09 to 48):** Need more than the 8 starter zones? Click **`+ Next unused`** right next to the zone picker (or pick any `(Unused - will enable)` slot), confirm the suggested **Zone type** and **Name zone** box, and click **Enable & assign**. RoomGuard enables that zone on the panel, names it, and connects your Home Assistant sensor in one click.
   - **Hiding unused simulated zones:** Once your real sensors are assigned, click **`Disable X unused simulated zones`** under **Zone assignments** so the left-hand **Zones** sidebar only shows your real sensors (you can re-enable any zone anytime in **Settings -> Panel** or **Settings -> Home Assistant**).

4. Now click **Lab door open** in Home Assistant Helpers and toggle it **ON** and **OFF**:
   - Watch the live dot under **Zone assignments** flip between **Closed** (green) and **OPEN** (amber).
   - Watch **Zone 1** open and close on RoomGuard's keypad! (Each zone's loop response setting adds a tiny ~0.4 second debounce just like real alarm wiring.)

---

## Step 8: How to Test the Alarm Panel (Two-Way Sync)

> **Important:** Do **NOT** assign `RoomGuard Test Panel` under *Wireless sensors -> Zones*. Alarm panels belong in the **Alarm panel sync** section!

### Connect the Test Panel in RoomGuard
1. Make sure RoomGuard is **Disarmed**.
2. Open **Settings -> Home Assistant** and find **Alarm panel sync**.
3. Open the dropdown and select **`RoomGuard Test Panel (alarm_control_panel.roomguard_test_panel)`**.
4. Pick **`Two-way sync (arm & disarm both)`**.
5. **HA panel PIN:**
   - **Recommended for real panels:** Leave **HA panel PIN** **blank**. RoomGuard forwards whatever code you type on its keypad straight to Home Assistant / ESPHome without storing your real code in plaintext config or YAML.
   - **For this local Test Lab:** Leave it blank if your RoomGuard keypad code matches the test code in `roomguard_lab.yaml` (`1234`), or enter the test lab's PIN here if you use a different code on RoomGuard's keypad. You can also move the lab PIN into Home Assistant's `secrets.yaml` (`code: !secret roomguard_test_code`) or delete the `code:` line in `roomguard_lab.yaml` completely (RoomGuard's own keypad still checks your real salted/hashed Master Code before disarming).
   - **Exit and entry timers** are controlled by the linked panel. RoomGuard estimates the countdown from the timings it learns. If you change the delay in Home Assistant, use **Reset** beside the learned timers in RoomGuard's **Home Assistant** settings and let one arming cycle finish.
   - **Open doors block arming:** Just like a real wall panel, if an assigned door or window zone is open, RoomGuard blocks arming from both RoomGuard's keypad and Home Assistant until the zone is closed or bypassed.

### Test A: Arm and Disarm from Home Assistant -> Watch RoomGuard Follow
1. In Home Assistant, go to **Settings → Devices & services → Entities**.
2. Find **RoomGuard Test Panel** and open its entity card.
3. Click **Arm away** (or **Arm home** / **Arm night**).
   - The lab uses a 15-second exit delay by default. RoomGuard follows when Home Assistant confirms the armed state.
4. Select **Disarm** on the Home Assistant card. If you configured a lab PIN, enter it when prompted. Check that RoomGuard shows **Disarmed** as well.

### Test B: Arm and Disarm from RoomGuard -> Watch Home Assistant Follow
1. Keep the `RoomGuard Test Panel` popup open in Home Assistant so you can watch it live.
2. On **RoomGuard's virtual keypad**, arm the system:
   - **RmG Classic / GuardSeries:** type **`1234`** (or hold **Stay** / **Away** on GuardSeries).
   - **VistaGuard 20P:** type **`1234` + `2`** (Away), **`1234` + `3`** (Stay), or **`1234` + `3` + `3`** (Night-Stay).
3. Watch **`RoomGuard Test Panel`** in Home Assistant immediately start arming and arm right along with RoomGuard!
4. Now disarm on **RoomGuard's virtual keypad** (`1234` on Classic/GuardSeries, or `1234` + `1` on VistaGuard 20P).
5. Watch **`RoomGuard Test Panel`** in Home Assistant immediately switch to **Disarmed**!

### Test C: Trigger an Entry Delay, Alarm, and Two-Way Bypass Sync
1. **Two-way zone bypass:** Open **Lab door open** (Zone 1) in Home Assistant so the panel shows **Not ready**.
   - On RoomGuard's keypad, bypass Zone 1 (`*101#` on GuardSeries, `*11#` on RmG Classic, or `1234` + `6` + `01` on VistaGuard 20P). Watch **`Lab bypassed zones`** (`input_text.roomguard_test_bypasses`) in Home Assistant Helpers automatically update to `BY:1`!
   - Clear or edit **`Lab bypassed zones`** in Home Assistant (for example, type `BY:1,BY:3` or clear it to blank) and watch RoomGuard immediately mirror the bypassed zones on its keypad.
2. Arm the panel from either side and wait until Home Assistant and RoomGuard show **Armed**.
3. Flip **Lab door open** ON in Home Assistant Helpers (to trigger Zone 1's entry delay and alarm, which also flips `RoomGuard Test Panel` to **Triggered**), **OR** open **Developer tools -> Actions**, run `alarm_control_panel.alarm_trigger` against `alarm_control_panel.roomguard_test_panel` to test a physical-panel entry delay and alarm.
4. Disarm from **either** RoomGuard's keypad (`1234` / `12341`) **or** Home Assistant (`1234` -> **Disarm**).

### Test D: Test Automatic Disconnect Detection
1. In VirtualBox, pause the Home Assistant VM (or click **Disconnect** in RoomGuard).
2. Within a few seconds, RoomGuard's status card turns into a **red X (`Disconnected`)** and raises a supervisory link trouble while keeping your last confirmed armed state.
3. Resume the VM (or click **Reconnect**). Watch RoomGuard show the **spinning blue ring (`Connecting...`)**, then return to the **green checkmark (`Connected`)**.

---

## Step 9: Using Real Wireless Sensors and Real Physical Alarm Panels

Once the lab works, connecting real hardware works the exact same way:

- **Wireless sensors (Zigbee, Z-Wave, Thread/Matter, Wi-Fi, ESPHome, RF):** Pair your door/window contacts, PIR motion detectors, smoke/CO detectors, water leak sensors, smart locks, or garage covers in Home Assistant first. They appear automatically in the clean, searchable **Wireless sensors -> Zones** browser (with category filters for **Sensors**, **Doors & Motion**, **Cameras**, and **All**). Click any sensor, use **`+ Next unused`** to add new zones with auto-suggested zone types and inline zone names in one click, and click **Disable unused simulated zones** to keep the sidebar focused on your actual sensors. If a wireless sensor goes offline or runs out of battery (`unavailable`), RoomGuard raises a supervisory zone fault instead of a false burglary alarm.
- **Home Assistant sirens & alarm outputs (two-way):** Under **Settings -> Home Assistant -> Sirens & alarm outputs**, click any real Zigbee/Z-Wave/Wi-Fi/ESPHome siren (`siren.*`), smart relay/plug (`switch.*`), strobe (`light.*`), or lab toggle (`input_boolean.roomguard_lab_siren`) in the dropdown (or click **`+ Quick-link Lab siren`**) to link it immediately. RoomGuard automatically turns linked outputs ON whenever RoomGuard's alarm siren sounds and turns them OFF when disarmed, AND manually turning a linked siren switch ON in Home Assistant immediately sounds RoomGuard's PC siren live (with a one-click **Silence** button in the top bar and Settings).
  - **Try the lab toggle first.** Start a short test and watch the toggle turn off in Home Assistant. Repeat with the real output only when everyone nearby knows you are testing.
  - **Plan for a connection drop.** A timed test relies on the running host to send the stop command. If Home Assistant disconnects, RoomGuard retries the stop on reconnect. Closing RoomGuard or switching servers can prevent that retry. Set a device-side time limit where available and keep a way to stop the sound directly.
- **Physical alarm panels** appear through a compatible Home Assistant bridge such as EnvisaLink or an ESPHome Keybus/ECP bridge. Select the partition's `alarm_control_panel.*` entity or a supported ESPHome partition status sensor in **Settings → Home Assistant → Alarm panel sync**. An Alarmo or Manual Alarm entity can also be linked when Home Assistant runs the alarm itself. For an ESPHome template panel, use `code: '{{ code }}'` to pass through the entered PIN and store any configured fallback PIN in `secrets.yaml`.
  - **Independent** makes RoomGuard the controller for its own zones.
  - **Two-way sync (arm & disarm both)** enables arm and disarm commands from RoomGuard. The linked panel controls the actual arming state and timers. Available modes and bypass controls depend on the bridge.
  - **Follow real panel only (read-only)** mirrors the panel state. Use the physical keypad to operate the panel.
  - **Automatic ESPHome Keybus / ECP integration:** When an ESPHome bridge exposes `sensor.*_zone_status` (`zs`), `fa_1`/`fire_1`, `armi_1`, and `esphome.<node>_alarm_keypress` / `set_alarm_state` services, RoomGuard auto-detects them to mirror real-panel bypasses, alarmed zones, Instant/Night/Away modes, and fire alarms (Temporal-3) two-way with zero extra YAML.
  - **Preventing double alarms:** When linked to a real panel whose sensors are also mapped into RoomGuard zones, check **Real panel handles alarms for Home Assistant zones (prevent double alarms)**. RoomGuard will still show live open/closed zone status, bypasses, and play Door Chime / voice chimes, while letting your real panel handle entry delays and alarms without duplicate sirens.
  - **Match your real zone list:** Open the flip-down door on your real wall keypad and copy the zone numbers, names, and types written by your installer directly into **Settings -> Panel -> Zone programming** or **Settings -> Home Assistant -> Wireless sensors -> Zones**.

## Plan your home setup

Start with **one entry door, one keypad, and one siren**. Add extra sensors, speakers, and phone alerts after you can run a full arm and disarm cycle.

| What you have | Who controls the alarm | Where the tablet connects |
| --- | --- | --- |
| A working physical panel with a bridge | The physical panel handles its sensors, timing, siren, and monitoring. Home Assistant shares its state with RoomGuard. | Pair with a RoomGuard desktop host to mirror its chosen classic keypad. |
| A Home Assistant alarm such as Alarmo or Manual Alarm | Home Assistant handles the alarm and its timers. Use Home Assistant automations to run the siren. | Connect Android directly to Home Assistant or pair it with a RoomGuard host linked to that alarm. |
| A webcam or Home Assistant sensors and RoomGuard | RoomGuard in **Independent** mode handles the zones, timing, and alarm. Home Assistant can supply sensors and run outputs. | Pair with the RoomGuard desktop host. |

1. **Put the keypad where you enter.** Mount the tablet within reach on your normal way in, with a cable routed clear of the doorway. Enable **Wall Keypad mode** and set the lighting and black-screen timeout. The tablet can provide chimes, zone status, and the classic keypad experience while the host or linked panel stays armed if the tablet loses power. [Android wall mode and pairing](NETWORK_KEYPADS.md)
2. **Start with a front-door contact.** Name it **Front Door** and give your normal entry door a delay long enough to reach the keypad. If RoomGuard owns the zones, use an **Instant** zone for a window you never use to enter and a **Stay/Away** motion zone where you want people to move around in Stay mode. Enable the door chime for everyday feedback. For a linked panel, program the timings and zone behavior on the controller that owns them.
3. **Give the host its own siren.** An Ethernet-connected mini-PC with a wired USB or analog speaker makes a practical always-on host. Put the speaker somewhere ventilated where it can be heard from the rooms you need to cover. RoomGuard can stay minimized with the physical display off and an active graphical session. Set the OS to stay awake on mains power and enable **Open RoomGuard when I sign in to this computer**. Test a reboot with the screen disconnected so you know when the app and its audio output are ready. Home Assistant OS can run in a VM on the same desktop-capable host. A separate Home Assistant device can [alert when the RoomGuard PC goes offline](#alert-when-the-roomguard-pc-goes-offline). For local operation during short power cuts, put the host, router, and any required sensor hub on backup power.
4. **Test it like you’ll use it.** Check that the door appears open on the tablet. Close it, arm Away, wait for the controller to confirm Armed, then open the door and disarm during the entry delay. Test the speaker separately. Finally, switch the tablet off and verify the host or physical panel can still sound its own siren during a planned alarm test. Put a monitored system on test with your monitoring provider before creating a live alarm.

## Use an existing EnvisaLink panel

An already-installed EnvisaLink EVL3 or EVL4 connects a compatible DSC or Honeywell panel to Home Assistant. Home Assistant exposes an alarm entity for each configured partition and a binary sensor for each configured zone. The physical keypad and panel continue to handle the system locally. [Home Assistant EnvisaLink integration](https://www.home-assistant.io/integrations/envisalink/)

1. In Home Assistant, open **Settings → Devices & services → Entities**. If your EnvisaLink partition and zones already appear there, open a door and verify its sensor changes, then skip to step 3.
2. If the integration is new, find the EnvisaLink board's LAN address in your router's device list. Use the login for the board's local web interface. Add or edit the `envisalink:` section in Home Assistant's `configuration.yaml` using this example for an EVL4 on a DSC panel. Use `panel_type: HONEYWELL` for a Honeywell installation or `evl_version: 3` for an EVL3. Replace the example address, zone, and partition numbers with yours. [EnvisaLink configuration fields](https://www.home-assistant.io/integrations/envisalink/)

   ```yaml
   envisalink:
     host: 192.168.1.50
     panel_type: DSC
     evl_version: 4
     user_name: !secret envisalink_username
     password: !secret envisalink_password
     partitions:
       1:
         name: Home Alarm
     zones:
       1:
         name: Front Door
         type: door
   ```

   Add the board's login in `secrets.yaml`, replacing the example strings. Check the configuration under **Developer tools → YAML**, restart Home Assistant, and confirm the entities appear.

   ```yaml
   envisalink_username: "your device username"
   envisalink_password: "your device password"
   ```

3. While disarmed, open **RoomGuard → Settings → Home Assistant → Alarm panel sync**. Select your partition's `alarm_control_panel.*` entity and choose **Follow real panel only (read-only)**. Enable **Real panel handles alarms for HA zones (prevent double alarms)**. In **Wireless sensors → Zones**, assign the door sensor and use the label from your physical keypad. Watch the virtual keypad follow one arm and disarm cycle at the physical keypad.
4. For keypad control from RoomGuard, select **Two-way sync (arm & disarm both)** while disarmed. Start with Away and Disarm. Leave **HA panel PIN** blank to pass through the code entered on RoomGuard when needed. That code needs to pass RoomGuard's own keypad check first. Keep the real panel's entry and exit delays set on the real panel. Match the classic keypad face to your system and use the physical keypad for installer programming and bridge-specific functions.

For a monitored panel, leave the webcam off during your first linked test and use mirrored zones. EnvisaLink can interpret Home Assistant's `alarm_trigger` action as a real panic alarm. Use arm and disarm for setup checks and run alarm tests with the monitoring provider aware. [EnvisaLink alarm actions](https://www.home-assistant.io/integrations/envisalink/#actions)

## Set up Reolink and Cast alarm audio

Choose one signal to start both automations below. The examples use `alarm_control_panel.home_alarm` changing to `triggered`. Use this when your Home Assistant or physical panel owns the alarm.

If you want **RoomGuard's siren and Silence controls** to drive the audio, create a **Toggle** at **Home Assistant → Settings → Devices & services → Helpers → Create helper**. Name it **RoomGuard Alarm Audio**. In RoomGuard, select its `input_boolean.*` entity under **Settings → Home Assistant → Sirens & alarm outputs**. In each example, replace every `alarm_control_panel.home_alarm` with the helper's ID and change every `"triggered"` to `"on"`. Select the helper in RoomGuard and use the speakers as automation targets.

In Home Assistant, create each automation separately under **Settings → Automations & scenes → Create automation → Create new automation**. Open the three-dot menu, choose **Edit in YAML**, paste one block, replace the example entity IDs with yours, and save. Find your exact IDs under **Settings → Devices & services → Entities**.

### Reolink Home Hub short siren playback

Under **Developer tools → Actions**, run `siren.turn_on` once on the Hub's siren entity and note how long its sample plays. The Home Hub action plays a short sample. Individual Reolink camera siren entities can expose a duration and stop control. The automation below requests one sample every two seconds for up to 30 plays. It stops sending requests when the alarm clears, and the last clip finishes on the Hub. Adjust the delay to match your sample if you hear clipping or gaps. [Home Assistant Reolink siren code](https://github.com/home-assistant/core/blob/dev/homeassistant/components/reolink/siren.py)

```yaml
alias: Play Reolink Hub siren during an alarm
mode: restart
triggers:
  - trigger: state
    entity_id: alarm_control_panel.home_alarm
    to: "triggered"
    id: start
  - trigger: state
    entity_id: alarm_control_panel.home_alarm
    from: "triggered"
    id: stop
actions:
  - condition: trigger
    id: start
  - repeat:
      while:
        - condition: state
          entity_id: alarm_control_panel.home_alarm
          state: "triggered"
        - condition: template
          value_template: "{{ repeat.index <= 30 }}"
      sequence:
        - action: siren.turn_on
          target:
            entity_id: siren.reolink_home_hub
        - delay: "00:00:02"
```

### Nest Mini and other Google Cast speakers

1. Add or discover the speaker through **Settings → Devices & services → Google Cast** and find its `media_player.*` entity. RoomGuard's siren picker lists on/off outputs. Home Assistant sends the audio to the speaker through its media player. [Google Cast integration](https://www.home-assistant.io/integrations/cast/)
2. In **Media → My media → Manage → Add media**, upload an MP3 you want to use for alarm audio. Name it `roomguard-siren.mp3` and place it at the top level of **My media** to match the example. A single 30–60 second file can play in one Cast session. Test it at a comfortable volume using `media_player.play_media` under **Developer tools → Actions**. If the speaker sees the action but stays silent, check the **Local network** URL in **Settings → System → Network**. Use a LAN address or hostname the speaker can reach. [Upload local media](https://www.home-assistant.io/more-info/local-media/add-media/) · [Cast media URLs](https://www.home-assistant.io/integrations/cast/#playing-media)
3. Add this automation to start the file when the alarm begins and stop playback when the alarm clears. Cast startup can take a moment. Use a locally controlled siren as your primary output if you need immediate sound.

```yaml
alias: Cast RoomGuard alarm audio to the Nest Mini
mode: restart
triggers:
  - trigger: state
    entity_id: alarm_control_panel.home_alarm
    to: "triggered"
    id: start
  - trigger: state
    entity_id: alarm_control_panel.home_alarm
    from: "triggered"
    id: stop
actions:
  - choose:
      - conditions:
          - condition: trigger
            id: start
        sequence:
          - action: media_player.play_media
            target:
              entity_id: media_player.nest_mini
            data:
              media_content_id: "media-source://media_source/local/roomguard-siren.mp3"
              media_content_type: "audio/mpeg"
    default:
      - action: media_player.media_stop
        target:
          entity_id: media_player.nest_mini
```

**Test the start and stop together.** With the Toggle helper, switch it on in Home Assistant and then off while the audio plays. For an alarm-entity trigger, use a test panel or a planned alarm test. Confirm that the Nest stops and the Hub finishes its current clip without starting another. Turn the helper back off after testing.

## Alerts in Home Assistant

RoomGuard tells Home Assistant what it's doing, so your automations, dashboards and phone always know when an alarm goes off. Turn these on under Settings > Home Assistant > Alerts in Home Assistant.

- **Status sensor.** `sensor.roomguard_alarm` uses Home Assistant's own alarm states: `disarmed`, `arming`, `armed_away`, `armed_home`, `armed_night`, `pending` (entry delay) and `triggered`. Its attributes include the panel, `ready`, `alarm_kind`, `alarm_zones`, `alarm_zone_names`, `troubles`, `ac_power`, `open_zones` and `bypassed_zones`. RoomGuard republishes it whenever the link comes back, so it's never stale.
- **Events.** `roomguard_state` fires on every state change, and `roomguard_alarm` fires when an alarm starts, with the kind, zones, zone names and a ready-made `message`.
- **Notifications.** A Home Assistant notification appears during an alarm and clears when you disarm. For phone alerts, enter your notify service (for example `notify.mobile_app_your_phone`) under Phone alerts, or use the automation example at the end of `roomguard_lab.yaml`.

RoomGuard never sends your code to these, and the lab panel has no code in its YAML. RoomGuard checks your code at its own keypad.

## When Home Assistant goes offline

RoomGuard treats Home Assistant sensors like a wireless panel treats its sensors. If Home Assistant restarts, or a sensor or ESPHome device drops out briefly, every zone keeps its last known state and nothing beeps. Only a sensor, or the whole link, that stays gone for 3 minutes becomes a trouble, shown the way your keypad normally shows a supervision trouble. Everything clears by itself when Home Assistant is back, and an alarm that started while the link was down is still announced as soon as it returns.

## Alert when the RoomGuard PC goes offline

Run Home Assistant on a device with its own power and network connection. The Windows VM in the test lab can show how this works, but it goes offline with its host PC.

1. Copy [`roomguard_watchdog.yaml`](roomguard_watchdog.yaml) into your Home Assistant packages directory. Use the same package loading and configuration-check steps as for the test lab.
2. In RoomGuard, connect Home Assistant and enable **Settings → Home Assistant → Alerts in Home Assistant → Send armed check-ins to Home Assistant** while disarmed.
3. Arm once and verify that `timer.roomguard_watchdog` becomes active in Home Assistant. RoomGuard renews it every 30 seconds. After two minutes without a check-in, Home Assistant creates one persistent notification and fires `roomguard_watchdog_offline`. A new check-in clears the notification, and disarming cancels the timer.
4. Test by disconnecting the RoomGuard PC from the network while armed. Verify the notice on the separate device, then reconnect and disarm normally.

The package supervises one RoomGuard installation per Home Assistant instance. If Home Assistant runs on the same PC, a loss of the PC takes down both sides of the watchdog.

### Send the outage to ntfy

Add the following blocks to the Home Assistant package and replace the ntfy URL in `secrets.yaml` with your topic's publish URL. For a private topic, add an authorization header under `headers` using a separate secret. The Home Assistant host needs permission to publish to that topic.

```yaml
rest_command:
  roomguard_watchdog_ntfy:
    url: !secret roomguard_watchdog_topic_url
    method: POST
    headers:
      Title: RoomGuard missed a check-in
      Priority: "4"
    payload: RoomGuard was armed and has stopped checking in.
```

Append this item to the package's existing `automation:` list.

```yaml
  - id: roomguard_watchdog_ntfy_alert
    alias: RoomGuard watchdog sends ntfy alert
    triggers:
      - trigger: event
        event_type: roomguard_watchdog_offline
    actions:
      - action: rest_command.roomguard_watchdog_ntfy
```
