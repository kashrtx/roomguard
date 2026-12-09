#!/usr/bin/env python3
"""Exercise the installed signed APK against the actual Linux release binary."""
import base64
from contextlib import contextmanager
import csv
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import socket
import socketserver
import struct
import subprocess
import time
import threading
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
# VISTA field *34 sets a short exit delay for observing the complete transition.
(profile / 'panel-vista20p.json').write_text(json.dumps({
    'ee': {'sections': {'34': '15'}}, 'clean_exit': True,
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


def desktop_word(name, case_sensitive=False, crop=None):
    png = screenshot()
    left, top, scale = 0, 0, 1
    if crop is not None:
        left, top, right, bottom = crop
        scale = 2
        region = Image.open(io.BytesIO(png)).crop(crop)
        region = region.resize(((right - left) * scale, (bottom - top) * scale), Image.Resampling.LANCZOS)
        buffer = io.BytesIO()
        region.save(buffer, format='PNG')
        png = buffer.getvalue()
    raw = subprocess.check_output(['tesseract','stdin','stdout','--psm','11','tsv'],
                                  input=png, env=env, stderr=subprocess.DEVNULL)
    for row in csv.DictReader(io.StringIO(raw.decode()), delimiter='\t'):
        content = row['text']
        matches = content == name if case_sensitive else content.casefold() == name.casefold()
        if matches:
            x, y, width, height = (int(row[k]) for k in ('left','top','width','height'))
            return left + (x + width // 2) // scale, top + (y + height // 2) // scale
    return None


def click_desktop(point):
    subprocess.run(['xdotool','mousemove',str(point[0]),str(point[1]),'click','1'], env=env, check=True)
    time.sleep(.25)


def approval_button():
    image = Image.open(io.BytesIO(screenshot())).convert("RGB")
    pixels = image.load()
    # Identify a solid action fill. Pairing code digits can have the same color.
    accents = {(57, 157, 103), (166, 214, 178)}
    for y in range(135, min(800, image.height - 10), 3):
        run_start = None
        for x in range(0, image.width, 3):
            if pixels[x, y] in accents:
                if run_start is None:
                    run_start = x
            elif run_start is not None:
                if x - run_start >= 49:
                    return (x + run_start) // 2, y + 5
                run_start = None
    return desktop_word("Approve", case_sensitive=True)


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
        controls = [node.get('text') or node.get('content-desc') for node in elements()
                    if node.get('text') or node.get('content-desc')]
        print('Visible Android controls:', [re.sub(r'\b\d{6}\b', '<pairing code>', label) for label in controls], flush=True)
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
        height = bottom - y
        adb('shell', 'input', 'swipe', mid, str(y + height * 3 // 4), mid, str(y + height // 4), '480')
    raise AssertionError('Missing scrollable control: ' + label)


def dismiss_keyboard():
    time.sleep(.25)
    keyboard = adb('shell','dumpsys','input_method')
    if b'mInputShown=true' in keyboard or b'mShowRequested=true' in keyboard:
        adb('shell','input','keyevent','4')
        time.sleep(.4)


def type_text(label, content):
    tap_scrolling(label)
    adb('shell','input','text',content)
    dismiss_keyboard()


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


@contextmanager
def home_assistant_fixture(drop_armed_event=False):
    alarm = 'alarm_control_panel.test_alarm'
    sensor = 'binary_sensor.test_contact'
    commands = []
    errors = []
    token = 'fixture-access-token'
    arm_finish = []
    ready = threading.Event()

    def alarm_entity(state):
        return {'entity_id': alarm, 'state': state, 'attributes': {
            'friendly_name': 'Test Direct Alarm', 'supported_features': 7, 'delay': 5,
            'next_state': 'armed_night', 'code_arm_required': True,
        }}

    class HomeSocket(socketserver.StreamRequestHandler):
        def handle(self):
            try:
                self.connection.settimeout(160)
                headers = {}
                assert self.rfile.readline().startswith(b'GET /api/websocket ')
                while (line := self.rfile.readline().strip()):
                    name, value = line.split(b':', 1)
                    headers[name.lower()] = value.strip()
                accept = base64.b64encode(hashlib.sha1(headers[b'sec-websocket-key']
                    + b'258EAFA5-E914-47DA-95CA-C5AB0DC85B11').digest()).decode('ascii')
                self.wfile.write(('HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n'
                    f'Connection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n').encode())

                def send(value):
                    data = json.dumps(value).encode('utf-8')
                    header = bytes((0x81, len(data))) if len(data) < 126 else b'\x81\x7e' + struct.pack('!H', len(data))
                    self.wfile.write(header + data)

                def receive():
                    header = self.rfile.read(2)
                    if len(header) != 2 or header[0] & 15 == 8:
                        raise EOFError
                    size = header[1] & 127
                    assert header[1] & 128 and size < 127
                    if size == 126:
                        size = struct.unpack('!H', self.rfile.read(2))[0]
                    assert size <= 8192
                    mask = self.rfile.read(4)
                    data = self.rfile.read(size)
                    return json.loads(bytes(value ^ mask[i % 4] for i, value in enumerate(data)))

                send({'type': 'auth_required'})
                assert receive()['access_token'] == token
                send({'type': 'auth_ok'})
                while True:
                    message = receive()
                    kind = message['type']
                    if kind == 'ping':
                        send({'id': message['id'], 'type': 'pong'})
                        continue
                    state = 'disarmed'
                    if drop_armed_event and commands and commands[-1] == 'alarm_arm_night':
                        state = 'arming' if time.monotonic() < arm_finish[-1] else 'armed_night'
                    states = [
                        alarm_entity(state),
                        {'entity_id': sensor, 'state': 'on', 'attributes': {'friendly_name': 'Test Front Door', 'device_class': 'door'}},
                    ]
                    send({'id': message['id'], 'type': 'result', 'success': True,
                          'result': states if kind == 'get_states' else None})
                    if kind == 'get_states':
                        ready.set()
                    if kind == 'call_service':
                        pin = '1234' if drop_armed_event else '9876'
                        assert message['target']['entity_id'] == alarm and message['service_data']['code'] == pin
                        service = message['service']
                        commands.append(service)
                        if service == 'alarm_arm_night' and drop_armed_event:
                            arm_finish.append(time.monotonic() + 5)
                            state = 'arming'
                        else:
                            state = 'armed_away' if service == 'alarm_arm_away' else 'disarmed'
                        send({'id': 1, 'type': 'event', 'event': {'event_type': 'state_changed', 'data': {
                            'entity_id': alarm, 'new_state': alarm_entity(state)
                        }}})
            except (EOFError, BrokenPipeError, ConnectionResetError):
                pass
            except Exception as failure:
                errors.append(failure)

    with socketserver.ThreadingTCPServer(('127.0.0.1', 0), HomeSocket) as server:
        server.daemon_threads = True
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield server.server_address[1], token, commands, errors, arm_finish, ready
        finally:
            server.shutdown()


def check_home_assistant():
    with home_assistant_fixture() as (port, token, commands, errors, _, _):
        tap('Settings')
        tap_scrolling('Home Assistant')
        tap_scrolling('Connect Home Assistant')
        type_text('Home Assistant URL', f'http://10.0.2.2:{port}')
        type_text('Long-lived access token', token)
        tap_scrolling('Home Assistant alarm PIN (optional)')
        adb('shell', 'input', 'text', '9876')
        dismiss_keyboard()
        tap('Connect')
        find('Choose an alarm panel under Home Assistant.', substring=True)
        tap_scrolling('Choose alarm panel')
        x, y = position(find('Test Direct Alarm', substring=True))
        adb('shell', 'input', 'tap', str(x), str(y))
        tap_scrolling('Allow arm and disarm from this keypad')
        tap_scrolling('Choose sensors to display')
        x, y = position(find('Test Front Door', substring=True))
        adb('shell', 'input', 'tap', str(x), str(y))
        tap('Save')
        tap('Done')
        find('RoomGuard · Home Assistant')
        tap('Zones')
        find('Test Front Door')
        find('Open')
        tap('Close')
        keys(('1 Off', '2 Away', '3 Stay', '4 Max', '2 Away'))
        wait_for(lambda: commands == ['alarm_arm_away'], 12)
        find('Armed away', substring=True)
        keys(('1 Off', '2 Away', '3 Stay', '4 Max', '1 Off'))
        wait_for(lambda: commands == ['alarm_arm_away', 'alarm_disarm'], 12)
        assert not errors, errors
        print('Android connected straight to Home Assistant, displayed a sensor, and armed and disarmed the chosen alarm.', flush=True)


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
    generate = wait_for(lambda: desktop_word('Generate'))
    click_desktop(generate)

    def copy_pairing_code_button():
        # The large PIN digits and the smaller Copy label share a row. Isolate
        # the label so OCR doesn't merge it into the digits in the full window.
        x, y = generate
        label = (x + 77, y + 20, x + 297, y + 74)
        return desktop_word('Copy', crop=label) or desktop_word('Copy')

    click_desktop(wait_for(copy_pairing_code_button, 15))
    code = subprocess.check_output(['xclip','-o','-selection','clipboard'],
                                   env=env, timeout=5).decode().strip()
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
        x, y = position(ready_address)
        adb('shell', 'input', 'tap', str(x), str(y))
        address = next(node for node in elements() if node.get('class') == 'android.widget.EditText')
        if address.get('text') != '10.0.2.2':
            adb('shell', 'input', 'text', '10.0.2.2')
        dismiss_keyboard()
        find('10.0.2.2')
    wrong = '000001' if code == '000000' else '000000'
    type_text('Six-digit pairing code', wrong)
    find(wrong)
    tap('Request approval')
    find('That pairing code is incorrect.')
    field = next(node for node in elements() if node.get('class') == 'android.widget.EditText' and node.get('text') == wrong)
    x, y = position(field)
    adb('shell', 'input', 'tap', str(x), str(y))
    adb('shell', 'input', 'keyevent', '123', *(['67'] * 6))
    adb('shell', 'input', 'text', code)
    dismiss_keyboard()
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

    def armed_after_countdown():
        labels = [node.get('text', '') for node in elements()]
        assert 'Exit delay · 0 s' not in labels, 'The remote keypad is stuck at zero'
        return any(label.startswith('Armed ') for label in labels)

    wait_for(armed_after_countdown, 20)
    keys(('1 Off','2 Away','3 Stay','4 Max','1 Off'))
    find('Ready to arm',substring=True)
    print('The signed Android APK rejected a wrong PIN, resumed interrupted approval, and followed the desktop host through the complete exit delay and disarm.', flush=True)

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
    with home_assistant_fixture(drop_armed_event=True) as (port, token, commands, errors, arm_finish, ready):
        host.terminate()
        host.wait(timeout=15)
        # A fresh test profile has no recovery copy to overwrite the fixture.
        # Keep the existing host identity so the Android pairing can reconnect.
        linked_profile = profile / 'linked'
        linked_profile.mkdir()
        shutil.copyfile(profile / 'network-host.json', linked_profile / 'network-host.json')
        config = json.loads((profile / 'config.json').read_text())
        config['home_assistant'] = {
            'enabled': True, 'url': f'http://127.0.0.1:{port}', 'token': token,
            'follow_panel': 'alarm_control_panel.test_alarm',
            'panel_sync': 'TwoWay', 'publish_status': False,
        }
        (linked_profile / 'config.json').write_text(json.dumps(config))
        env['ROOMGUARD_DATA_DIR'] = str(linked_profile)
        host = desktop()
        assert ready.wait(20), f'Desktop did not request the Home Assistant baseline. Fixture errors: {errors}'
        find('RoomGuard · Connected')
        find('Ready to arm', substring=True)
        keys(('1 Off', '2 Away', '3 Stay', '4 Max', '3 Stay', '3 Stay'))
        try:
            wait_for(lambda: arm_finish, 6)
        except AssertionError as error:
            raise AssertionError(f'No NIGHT-STAY request arrived. Commands: {commands}. Fixture errors: {errors}') from error
        wait_for(lambda: any(node.get('text', '').casefold().startswith('armed night') for node in elements()), 9)
        assert time.monotonic() - arm_finish[0] < 5, 'Keypad waited for the regular HA refresh after arming'
        keys(off)
        wait_for(lambda: commands == ['alarm_arm_night', 'alarm_disarm'], 6)
        find('Ready to arm', substring=True)
        assert not errors, errors
        print('Paired Android sent one NIGHT-STAY command and disarmed a two-way Home Assistant panel after recovering a missed armed event.', flush=True)
    check_home_assistant()
    (results/'home-assistant.png').write_bytes(adb('exec-out','screencap','-p'))
except BaseException:
    print(adb('logcat', '-d', '-s', 'RoomGuardHome:V', 'AndroidRuntime:E').decode(errors='replace'), flush=True)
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
    shutil.rmtree(profile)
