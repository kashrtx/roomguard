#!/usr/bin/env python3
"""Check the installed release APK's actual layouts and keypad touch targets."""
import re
from pathlib import Path
import subprocess
import sys
import struct
import time
import xml.etree.ElementTree as ET


def adb(*args):
    return subprocess.check_output(["adb", *args])


def elements():
    adb("shell", "uiautomator", "dump", "/sdcard/roomguard-test.xml")
    return list(ET.fromstring(adb("shell", "cat", "/sdcard/roomguard-test.xml")).iter("node"))


def find(label, exact=True):
    end = time.monotonic() + 18
    while time.monotonic() < end:
        for node in elements():
            for attribute in ("content-desc", "text"):
                value = node.get(attribute, "")
                if (value.casefold() == label.casefold()) if exact else (label.casefold() in value.casefold()):
                    return node
        time.sleep(.3)
    raise AssertionError("Missing on-screen control: " + label)


def center(control):
    x, y, right, bottom = map(int, re.findall(r"\d+", control.get("bounds")))
    assert right > x and bottom > y
    return str((x + right) // 2), str((y + bottom) // 2)


def press(label):
    adb("shell", "input", "tap", *center(find(label)))


def find_scrolling(label, exact=True):
    for _ in range(18):
        ui = elements()
        for node in ui:
            values = (node.get("text", ""), node.get("content-desc", ""))
            if any(value == label if exact else value.startswith(label) for value in values):
                return node
        scroll = next(node for node in ui if node.get("scrollable") == "true")
        x, y, right, bottom = map(int, re.findall(r"\d+", scroll.get("bounds")))
        mid = str((x + right) // 2)
        height = bottom - y
        # Move by half a page without flinging past the next group of settings.
        adb("shell", "input", "swipe", mid, str(y + height * 3 // 4), mid, str(y + height // 4), "480")
    visible = [node.get("text") for node in ui if node.get("text")]
    raise AssertionError(f"Missing settings control: {label}. Visible text: {visible}")


def press_scrolling(label, exact=True):
    adb("shell", "input", "tap", *center(find_scrolling(label, exact)))


def hold(label):
    x, y = center(find(label))
    adb("shell", "input", "swipe", x, y, x, y, "750")


def raw_display():
    raw = adb("exec-out", "screencap")
    width, height, pixel_format = struct.unpack_from("<III", raw)
    assert pixel_format in (1, 2), pixel_format
    pixels = raw[-width * height * 4:]
    return width, height, pixels


def black_screen():
    width, height, pixels = raw_display()
    return not any(pixels[channel::4].strip(b"\0") for channel in range(3))



def rapid(labels, ui):
    commands = []
    for label in labels:
        control = next(node for node in ui if node.get("content-desc") == label)
        x, y, right, bottom = map(int, re.findall(r"\d+", control.get("bounds")))
        commands.append(f"input tap {(x + right) // 2} {(y + bottom) // 2}")
    adb("shell", "; ".join(commands))


def wait_for_exit_countdown():
    # The animated countdown changes faster than UI Automator's idle window.
    end = time.monotonic() + 18
    while time.monotonic() < end:
        shot = adb("exec-out", "screencap", "-p")
        header = subprocess.check_output(
            ["convert", "png:-", "-gravity", "northwest", "-crop", "35%x13%+0+0", "+repage",
             "-colorspace", "Gray", "-threshold", "45%", "-negate", "-resize", "150%", "png:-"], input=shot
        )
        text = subprocess.check_output(
            ["tesseract", "stdin", "stdout", "--psm", "6"], input=header, stderr=subprocess.DEVNULL
        ).decode()
        if re.search(r"^\s*Exit\b[^\n0-9]*[1-9][0-9]*\s*s\b", text, re.IGNORECASE | re.MULTILINE):
            return
    Path("roomguard-android-arm-failure.png").write_bytes(shot)
    print("Screen header:", text.strip(), flush=True)
    print(adb("logcat", "-d", "-t", "1200", "-s", "AndroidRuntime:E", "ActivityManager:I", "libc:F").decode(errors="replace"), flush=True)
    raise AssertionError("The Android screen did not show an active exit countdown")


def check_screenshot(name):
    image = adb("exec-out", "screencap", "-p")
    assert image[:8] == b"\x89PNG\r\n\x1a\n"
    width, height = int.from_bytes(image[16:20], "big"), int.from_bytes(image[20:24], "big")
    assert width > height, (width, height)
    with open(name + ".png", "wb") as out:
        out.write(image)


adb("install", "-r", sys.argv[1])
adb("shell", "pm", "clear", "org.roomguard.keypad")
adb("shell", "input", "keyevent", "82")
adb("shell", "am", "start", "-W", "-n", "org.roomguard.keypad/.MainActivity")
find("Voice")
press("LED")
find("Fire")
find("1")
check_screenshot("roomguard-android-led")
press("LCD")
find("Left")
find("Reset")
check_screenshot("roomguard-android-lcd")
press("Voice")
find("1 Off")
find("4 Max")
find("Police")
check_screenshot("roomguard-android-voice")
press("Close cover")
find("Open cover")
assert not any(node.get("content-desc") == "1 Off" for node in elements())
press("Open cover")
find("1 Off")
press("Zones")
find("Practice zones")
check_screenshot("roomguard-android-zones")
press("Close")
press("Settings")
check_screenshot("roomguard-android-settings")
press_scrolling("Updates", exact=False)
find("Check for updates automatically")
find("Check now")
check_screenshot("roomguard-android-updates")
press("Done")
press("Settings")
press_scrolling("Home Assistant")
find("Connect Home Assistant")
check_screenshot("roomguard-android-home-assistant")
press("Done")
press("Settings")
press_scrolling("Join a RoomGuard host")
find("Six-digit pairing code")
check_screenshot("roomguard-android-pairing")
press("Close")
keypad = elements()
settings_button = next(node for node in keypad if "Settings" in (node.get("text"), node.get("content-desc")))
rapid(("1 Off", "2 Away", "3 Stay", "4 Max", "2 Away"), keypad)
wait_for_exit_countdown()
adb("shell", "input", "keyevent", "KEYCODE_BACK")
# Use the saved touch targets while the countdown is animating. Opening
# Settings or leaving the activity would prevent the OFF sequence from working.
adb("shell", "input", "tap", *center(settings_button))
rapid(("1 Off", "2 Away", "3 Stay", "4 Max", "1 Off"), keypad)
find("Ready to arm", exact=False)
press("Settings")
find("Keypad settings")
press("Done")
print("Landscape, all three desktop-art keypads, cover masking, the zone drawer, short-code dialog, and native code entry passed.")

# Wall mode starts with an open panel at natural proportions and temporary controls.
press("Settings")
press_scrolling("Wall Keypad mode")
press("Got it")
press_scrolling("Lighting · Auto")
press("Day")
press("Done")
find("1 Off")
assert not any(node.get("text") in ("Zones", "Settings", "Voice") for node in elements())
hold("Wall keypad controls")
press("LED")
find("1")
check_screenshot("roomguard-android-wall-led")
hold("Wall keypad controls")
press("LCD")
find("Left")
check_screenshot("roomguard-android-wall-lcd")
hold("Wall keypad controls")
press("Voice")
find("1 Off")
hold("Wall keypad controls")
press("Settings")
press_scrolling("Lighting ·", exact=False)
press("Night")
press("Done")
check_screenshot("roomguard-android-wall-night")
hold("Wall keypad controls")
press("LED")
find("1")
check_screenshot("roomguard-android-wall-night-led")
hold("Wall keypad controls")
press("LCD")
find("Left")
check_screenshot("roomguard-android-wall-night-lcd")
hold("Wall keypad controls")
press("Voice")
find("1 Off")
width, height, pixels = raw_display()
assert pixels[:3] == bytes(3), "Outside the panel must be pitch black"
assert not black_screen(), "The keypad should be visible after using Settings"

# Verify the transient chrome goes away while the panel stays visible.
adb("shell", "input", "keyevent", "4")
find("Settings")
time.sleep(9)
assert not any(node.get("text") == "Settings" for node in elements())
find("1 Off")
hold("Wall keypad controls")
press("Settings")
press_scrolling("Black screen · 2 minutes")
press("15 seconds")
press("Done")
fire = center(find("Fire"))
find("Wake keypad")
assert black_screen(), "Idle mode must leave the whole display black"
# Wake with a hold where the Fire key was. The gesture must never activate it.
adb("shell", "input", "swipe", *fire, *fire, "2300")
find("1 Off")
hold("Wall keypad controls")
find("Ready to arm", exact=False)
assert not black_screen()
print("Wall mode fills the screen with all three desktop faces, hides controls, dims the face, blanks to black, and safely consumes the first wake gesture.")

# Check the compact layout by increasing font size on the same landscape device.
try:
    adb("shell", "settings", "put", "system", "font_scale", "1.4")
    adb("shell", "am", "force-stop", "org.roomguard.keypad")
    adb("shell", "am", "start", "-W", "-n", "org.roomguard.keypad/.MainActivity")
    hold("Wall keypad controls")
    find("Choose keypad", exact=False)
    find("Settings")
    check_screenshot("roomguard-android-wall-large-text")
    press("Settings")
    find_scrolling("Play siren on this device")
    check_screenshot("roomguard-android-settings-large-text")
finally:
    adb("shell", "settings", "put", "system", "font_scale", "1.0")
