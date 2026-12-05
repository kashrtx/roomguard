#!/usr/bin/env python3
"""Check the installed release APK's actual layouts and keypad touch targets."""
import re
import subprocess
import sys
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


def press(label):
    control = find(label)
    x, y, right, bottom = map(int, re.findall(r"\d+", control.get("bounds")))
    assert right > x and bottom > y
    adb("shell", "input", "tap", str((x + right) // 2), str((y + bottom) // 2))


def rapid(labels):
    ui = elements()
    commands = []
    for label in labels:
        control = next(node for node in ui if node.get("content-desc") == label)
        x, y, right, bottom = map(int, re.findall(r"\d+", control.get("bounds")))
        commands.append(f"input tap {(x + right) // 2} {(y + bottom) // 2}")
    adb("shell", "; ".join(commands))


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
press("Close")
press("Settings")
press("Join a RoomGuard host")
find("Six-digit pairing code")
press("Close")
rapid(("1 Off", "2 Away", "3 Stay", "4 Max", "2 Away"))
find("Exit delay", exact=False)
rapid(("1 Off", "2 Away", "3 Stay", "4 Max", "1 Off"))
find("Ready to arm", exact=False)
print("Landscape, all three desktop-art keypads, cover masking, the zone drawer, short-code dialog, and native code entry passed.")
