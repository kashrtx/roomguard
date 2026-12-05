#!/usr/bin/env python3
"""Exercise the installed signed APK against the actual Linux release binary."""
import csv
import io
import json
import os
from pathlib import Path
import re
import socket
import subprocess
import time
import sys
import xml.etree.ElementTree as ET

from PIL import Image

base = Path.cwd()
results = base / 'qa-results'
results.mkdir(exist_ok=True)
profile = results / 'profile'
profile.mkdir(exist_ok=True)
(profile / 'config.json').write_text(json.dumps({
    'setup_done': True, 'model': 'Vista20p', 'camera': {'enabled': False}, 'check_updates': False,
    'lan': {'mode': 'Host', 'name': 'RoomGuard QA host'},
}))
env = dict(os.environ, ROOMGUARD_RENDERER='gl', LIBGL_ALWAYS_SOFTWARE='1',
           ROOMGUARD_DATA_DIR=str(profile), OMP_THREAD_LIMIT='1')


def adb(*args):
    return subprocess.check_output(['adb', *args], timeout=35)


def wait_for(callback, timeout=25):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        result = callback()
        if result:
            return result
        time.sleep(.35)
    raise AssertionError('No update from ' + callback.__name__)


def screenshot():
    return subprocess.check_output(['import', '-window', 'root', 'png:-'], env=env)


def desktop_word(name):
    raw = subprocess.check_output(['tesseract','stdin','stdout','--psm','11','tsv'],
                                  input=screenshot(), env=env, stderr=subprocess.DEVNULL)
    for row in csv.DictReader(io.StringIO(raw.decode()), delimiter='\t'):
        if row['text'].casefold() == name.casefold():
            x, y, width, height = (int(row[k]) for k in ('left','top','width','height'))
            return x + width // 2, y + height // 2
    return None


def click_desktop(point):
    subprocess.run(['xdotool','mousemove',str(point[0]),str(point[1]),'click','1'], env=env, check=True)
    time.sleep(.25)


def approval_button():
    image = Image.open(io.BytesIO(screenshot())).convert('RGB')
    coordinates = [(x, y) for y in range(135, min(800, image.height), 3)
                   for x in range(0, image.width, 4) if image.getpixel((x,y)) == (57,157,103)]
    if len(coordinates) > 30:
        return tuple(sum(point[i] for point in coordinates) // len(coordinates) for i in range(2))
    return None


def elements():
    adb('shell','uiautomator','dump','/sdcard/roomguard-lan.xml')
    return list(ET.fromstring(adb('shell','cat','/sdcard/roomguard-lan.xml')).iter('node'))


def find(label, substring=False):
    def find_enabled_control():
        for node in elements():
            for key in ('text','content-desc'):
                value = node.get(key, '').casefold()
                if label.casefold() == value or substring and label.casefold() in value:
                    return dict(node.attrib)
        return None
    try:
        return wait_for(find_enabled_control,40)
    except AssertionError as error:
        raise AssertionError('Missing Android control or state: ' + label) from error


def position(node):
    x, y, x2, y2 = map(int, re.findall(r'\d+',node.get('bounds')))
    return (x+x2)//2,(y+y2)//2


def tap(label):
    x,y = position(find(label))
    adb('shell','input','tap',str(x),str(y))


def tap_scrolling(label):
    for _ in range(8):
        ui = elements()
        for node in ui:
            if label in (node.get('text'), node.get('content-desc')):
                x, y = position(node)
                adb('shell', 'input', 'tap', str(x), str(y))
                return
        scroll = next(node for node in ui if node.get('scrollable') == 'true')
        x, y, right, bottom = map(int, re.findall(r'\d+', scroll.get('bounds')))
        mid = str((x + right) // 2)
        adb('shell', 'input', 'swipe', mid, str(bottom - 12), mid, str(y + 14), '260')
    raise AssertionError('Missing scrollable control: ' + label)


def type_text(label, content):
    tap(label)
    adb('shell','input','text',content)
    time.sleep(.25)
    keyboard = adb('shell','dumpsys','input_method')
    if b'mInputShown=true' in keyboard or b'mShowRequested=true' in keyboard:
        adb('shell','input','keyevent','4')


def keys(labels):
    ui = elements()
    commands = []
    for label in labels:
        x,y = position(next(node for node in ui if node.get('content-desc') == label))
        commands.append(f'input tap {x} {y}')
    adb('shell','; '.join(commands))


def desktop():
    destination = (results/'desktop.log').open('a')
    try:
        return subprocess.Popen([sys.argv[2]], env=env,
                                stdout=destination, stderr=subprocess.STDOUT)
    finally:
        destination.close()


def discover():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.settimeout(.45)
    try:
        s.sendto(b'RoomGuard discover 1',('127.0.0.1',37854))
        answer, source = s.recvfrom(1024)
        return source[0] == '127.0.0.1' and json.loads(answer)['name'] == 'RoomGuard QA host'
    except TimeoutError:
        return False
    finally:
        s.close()


def desk_ready():
    search = subprocess.run(['xdotool', 'search', '--onlyvisible', '--name', '^RoomGuard$'],
                            env=env, stdout=subprocess.DEVNULL)
    return search.returncode == 0


host = desktop()
try:
    wait_for(discover)
    wait_for(desk_ready)
    for _ in range(5):
        tab = desktop_word('Network')
        if tab:
            click_desktop(tab)
            break
        click_desktop((1407,28))
    else:
        raise AssertionError('Desktop Network settings did not open')
    # Emulator NAT does not guarantee UDP broadcasts reach the runner. Exercise the host's
    # actual discovery socket with the same seeking announcement sent by both keypad clients.
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as beacon:
        beacon.sendto(b'RoomGuard seeking 1 TestTablet', ('127.0.0.1', 37854))
        wait_for(lambda: desktop_word('TestTablet'), 12)
    for _ in range(5):
        button = wait_for(lambda:desktop_word('Generate'))
        click_desktop(button)
        copy = desktop_word('Copy')
        if copy:
            click_desktop(copy)
            break
    else:
        raise AssertionError('Desktop code did not generate')
    code = subprocess.check_output(['xclip','-o','-selection','clipboard'],env=env).decode().strip()
    assert re.fullmatch(r'[0-9]{6}',code), 'Code length or formatting is incorrect'

    adb('install', '-r', sys.argv[1])
    adb('shell','pm','clear','org.roomguard.keypad')
    adb('shell','input','keyevent','82')
    adb('shell','am','start','-W','-n','org.roomguard.keypad/.MainActivity')
    tap('Settings')
    tap_scrolling('Join a RoomGuard host')
    print('Opened Android pairing settings.',flush=True)
    # Both discovery and manual entry are supported. The emulator routes 10.0.2.2
    # to the runner's desktop host and may already have filled it in via discovery.
    ready_address = next(node for node in elements() if node.get('class') == 'android.widget.EditText')
    entered_address = ready_address.get('text')
    if entered_address == '10.0.2.2':
        print('Android found the desktop host through discovery.', flush=True)
    else:
        assert entered_address in ('', 'Host IPv4 address'), 'Unexpected host selected: ' + str(entered_address)
        type_text('Host IPv4 address', '10.0.2.2')
    wrong = '000001' if code == '000000' else '000000'
    type_text('Six-digit pairing code', wrong)
    tap('Request approval')
    find('That pairing code is incorrect.')
    field = next(node for node in elements() if node.get('class') == 'android.widget.EditText' and node.get('text') == wrong)
    x, y = position(field)
    adb('shell', 'input', 'tap', str(x), str(y))
    adb('shell', 'input', 'keyevent', '123', *(['67'] * 6))
    adb('shell', 'input', 'text', code)
    keyboard = adb('shell', 'dumpsys', 'input_method')
    if b'mInputShown=true' in keyboard or b'mShowRequested=true' in keyboard:
        adb('shell', 'input', 'keyevent', '4')
    tap('Request approval')
    print('Submitted the six-digit code to the desktop.',flush=True)
    button = wait_for(approval_button)
    assert not json.loads((profile/'network-host.json').read_text())['devices'], 'Joined before approval'
    # Break the real TCP session while this request is awaiting approval.
    closed = subprocess.check_output(['sudo', 'ss', '-K', 'state', 'established', 'sport', '=', ':37855'])
    assert b'37855' in closed, 'No pending keypad connection was interrupted'
    click_desktop(button)
    wait_for(lambda:bool(json.loads((profile/'network-host.json').read_text())['devices']))
    find('RoomGuard · Connected')
    find('1 Off')
    keys(('1 Off','2 Away','3 Stay','4 Max','2 Away'))
    find('Exit delay',substring=True)
    keys(('1 Off','2 Away','3 Stay','4 Max','1 Off'))
    find('Ready to arm',substring=True)
    print('The signed Android APK rejected a wrong PIN, resumed interrupted approval, and armed and disarmed the desktop host.', flush=True)

    off = ('1 Off', '2 Away', '3 Stay', '4 Max', '1 Off')
    fire_x, fire_y = position(find('Fire'))
    fire = tuple(map(str, (fire_x, fire_y)))
    adb('shell', 'input', 'swipe', *fire, *fire, '2300')
    find('Fire alarm', substring=True)
    keys(off)
    find('Disarmed · Alarm memory', substring=True)
    keys(off)
    find('Ready to arm', substring=True)
    adb('shell', 'input', 'swipe', *fire, *fire, '2300')
    find('Fire alarm', substring=True)
    keys(off + off)
    find('Ready to arm', substring=True)
    print('Android cleared VISTA fire memory with both deliberate and back-to-back OFF sequences.', flush=True)

    host.terminate()
    host.wait(timeout=15)
    find('Host offline')
    host = desktop()
    wait_for(discover)
    find('RoomGuard · Connected')
    find('Ready to arm',substring=True)
    print('Android reconnected with the same approved credential after the desktop host restarted.',flush=True)
    (results/'connected.png').write_bytes(adb('exec-out','screencap','-p'))
except BaseException:
    try:
        (results/'android-failure.png').write_bytes(adb('exec-out','screencap','-p'))
    except (OSError, subprocess.SubprocessError):
        pass
    raise
finally:
    if host.poll() is None:
        host.terminate()
        host.wait(timeout=15)
    # Do not keep the test host's identity, pairing credentials, or temporary invitation.
    import shutil
    shutil.rmtree(profile)
