#!/usr/bin/env python3
"""Brick release journey, run by device-check.sh --journey (host Python, real device).

Uses the existing FIFO, latency trace, nav-probe and grim seams. Each invocation
owns the shared host flock for at most nine minutes, with a device dead-man.
The installed UI is stopped by its exact PID; an isolated UI uses scratch data,
ROMs, SRAM, moments and status. Probe instances never write /tmp/pocket-ui.status.
Its original FIFO is parked and put back, inode intact.
No installer, service-row activation, reboot or power-off command is used.
"""
import argparse
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shlex
import signal
import struct
import subprocess
import sys
import tarfile
import tempfile
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
from owner_watch import OwnerWatch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import latency
import device_transfer
from nav import Frame

Q = shlex.quote
CARD = '/mnt/SDCARD/pocket-ui'
CFG = CARD + '/storage/.config/pocket-ui'
APP = CARD + '/app'
HW = '/tmp/pocket-ui/hwroot'
FIFO = '/tmp/pocket-ui.in'
# Driver controls written by brick-hw led-off / brick_hw::led_writes_with,
# including aggregate scale aliases changed by max_scale. No read-only names/help.
# Aggregate zones precede individual zones so restoring lr cannot overwrite l/r.
NIGHT_LED_FILES=('max_scale','max_scale_lr','max_scale_m','max_scale_f1f2',
                 'max_scale_l','max_scale_r','max_scale_f1','max_scale_f2') + tuple(
    f'effect{part}_{zone}' for zone in ('lr','m','f1','f2','l','r')
    for part in ('_rgb_hex','_duration','_cycles','')) + ('frame_hex','anim_frames_enable','effect_enable')


def night_led_restore(directory='/sys/class/led_anim'):
    return 'L='+Q(directory)+'''\n# Restore only known controls; pair zones/scales before individual overrides.
echo 0 >"$L/effect_enable"
[ ! -w "$L/anim_frames_enable" ] || echo 0 >"$L/anim_frames_enable"
for n in '''+' '.join(NIGHT_LED_FILES)+'''; do
 [ ! -f "$W/lights-before/$n" ] || tr -d '\\000' <"$W/lights-before/$n" >"$L/$n"
done
'''


def core_restore(directory='/tmp'):
    return 'C='+Q(directory)+'''
mkdir -p "$W/discard"
# Before parking finishes these files still belong to the owner.
if [ -e "$W/parked-ready" ]; then
 for f in "$C"/pocket-core* "$C"/pocket-perf.lock; do
  [ -f "$f" ] || [ -p "$f" ] || continue
  mv "$f" "$W/discard/"
 done
fi
for f in "$W/parked/"*; do
 [ -e "$f" ] || [ -p "$f" ] || continue
 mv "$f" "$C/"
done
'''


CLOCK_SNAPSHOT = '''for p in /sys/devices/system/cpu/cpufreq/policy*; do
 for n in scaling_min_freq scaling_max_freq scaling_governor; do
  f=$p/$n; [ -r "$f" ] || continue
  printf '%s\t%s\n' "$f" "$(cat "$f")"
 done
done'''
CLOCK_RESTORE = '''while IFS="$(printf '\\t')" read -r f value; do
 [ "$(cat "$f")" = "$value" ] || printf '%s\\n' "$value" >"$f"
done <"$W/clocks-before"
'''
SILENT_AMIXER = '''#!/bin/sh
case "$*" in
 *cset*"name=HpSpeaker Switch"*) exec amixer -q cset 'name=HpSpeaker Switch' off ;;
 *cset*"name=Headphone Switch"*) exec amixer -q cset 'name=Headphone Switch' off ;;
 *cset*"name=DAC volume"*) exec amixer -q cset 'name=DAC volume' 0,0 ;;
 *) exec amixer "$@" ;;
esac
'''


class DeviceBusy(RuntimeError):
    """No mutation is authorized while somebody else's game is running."""


def validate_night_args(args):
    if not getattr(args, 'night_soak', False):
        return
    if args.phase != 'sleep' or args.physical or not args.owner_watch_binary:
        raise ValueError('--night-soak requires --phase sleep, --owner-watch-binary and RTC wake (no --physical)')
    # Leave setup, evidence collection and restoration inside the existing
    # 480-second work budget. Never lengthen a lock/dead-man for a larger batch.
    if args.cycles < 1 or args.alarm_seconds < 10 or args.cycles*(args.alarm_seconds+35)+90 > 480:
        raise ValueError('night cycle/alarm budget exceeds this bounded session; split into smaller batches')


def kernel_delta(before, now):
    return now[len(before):] if now.startswith(before) else '\n'.join(line for line in now.splitlines() if line not in before.splitlines())


def night_kernel_health(delta):
    # The firmware's WLAN SDIO reinitialization is not the SD card's MMC path.
    # Allow only the previously observed signature; every other MMC error fails.
    known_sdio=r'^.*\bmmc2: error -22 whilst initialising SDIO card\s*$'
    fatal=re.sub(known_sdio, '', delta, flags=re.M)
    assert not re.search(r'Kernel panic|Oops:|BUG:|mmc.*(?:error|CRC)|sunxi-mmc.*error',fatal,re.I), 'kernel failure: '+fatal[-2000:]
    warnings=[line for line in delta.splitlines() if 'WARNING:' in line]
    known=[line for line in warnings if re.search(r'at net/core/skbuff.c:4383 skb_try_coalesce\+',line)]
    assert len(warnings)==len(known), 'unrecognized kernel warning: '+'\n'.join(line for line in warnings if line not in known)
    return {'known_wifi_warn':len(known), 'known_wifi_sdio':len(re.findall(known_sdio,delta,re.M))}


def events(code, down=True, kind=1):
    return b''.join(struct.pack('<qqHHi', 0, 0, t, c, v) for t, c, v in
                    [(kind, code, int(down)), (0, 0, 0)])


def file_map(blob):
    with tarfile.open(fileobj=io.BytesIO(blob)) as ar:
        return {m.name: ar.extractfile(m).read() for m in ar if m.isfile()}




def is_idle_shelf(frame, theme):
    # Cabinet has one real shelf per system; B has no level above that shelf.
    return frame['screen']=='shelf' or (theme=='cabinet' and frame['screen']=='games')


def mixer_differences(before, after):
    def controls(text):
        return {block.splitlines()[0]:block for block in re.split(r'(?=^numid=)',text,flags=re.M)
                if block.startswith('numid=') and "name='DAC volume'" not in block.splitlines()[0]}
    a,b=controls(before),controls(after)
    return sorted(name for name in a.keys()|b.keys() if a.get(name)!=b.get(name))


def seed_read_caches(remote, source, target):
    # A new scratch data directory must not turn a steady-shelf benchmark into
    # a background checksum scan of the entire ROM collection. Existing game
    # identity and picture caches keep their timestamps; settings stay private.
    folders=('covers','snaps','titles','identify','wikipedia','game-descriptions')
    for folder in folders:
        src=source+'/'+folder
        remote.run('if [ -d '+Q(src)+' ]; then cp -pR '+Q(src)+' '+Q(target)+'/; fi',timeout=45)


def percentile(values, p):
    return latency.percentile(values, p) if values else None


def process_ticks(stat):
    fields=stat.rsplit(') ',1)[1].split()
    return int(fields[11])+int(fields[12])


def clock_ticks(auxv):
    return next(value for kind,value in struct.iter_unpack('<QQ',auxv) if kind==17)


def fatal_log_lines(log):
    # Same distinction as device-check.sh: a ROM named Crash Bandicoot is not
    # a crash, but a terminated core must fail the journey as well as a UI panic.
    pattern=r'panicked at|panic:|segmentation fault|sigsegv|sigabrt|stack overflow|fatal (?:runtime )?error|\bcrashed\b|pocket-ui ended with [1-9]'
    return [line for line in log.splitlines() if re.search(pattern,line,re.I)]


def held_metrics(events, ui, button, after):
    down=next(e for e in events if e['pid']==ui and e['event']=='input' and e.get('button')==button and e.get('down') and e['t']>=after)
    up=next(e for e in events if e['pid']==ui and e['event']=='input' and e.get('button')==button and not e.get('down') and e['t']>down['t'])
    frames=[e for e in events if e['event']=='frame' and e['pid']==ui and down['t']<=e['t']<=up['t']]
    paints=[float(e['detail'].split()[0]) for e in events if e['event']=='paint' and e['pid']==ui and down['t']<=e['t']<=up['t']]
    intervals=[(b['t']-a['t'])/1000 for a,b in zip(frames,frames[1:])]
    seconds=(up['t']-down['t'])/1_000_000
    return {'frames':len(frames),'seconds':seconds,'fps':len(frames)/seconds,
            'interval_p50_ms':percentile(intervals,50),'interval_p95_ms':percentile(intervals,95),
            'interval_p99_ms':percentile(intervals,99),'interval_max_ms':max(intervals,default=None),
            'paint_p50_ms':percentile(paints,50),'paint_p95_ms':percentile(paints,95)}


def game_frame(events, after):
    # The Brick software-present path reports fast_switch's real first-frame
    # acknowledgement as a step; the GL path also emits core-frame.
    return next((e for e in events if e['t']>after and e.get('prog')=='pocket-core'
                 and (e['event']=='core-frame' or
                      (e['event']=='step' and e.get('detail')=='first frame'))),None)


def route_table(path, family):
    """{system: (emulator, core, source)} of one family of scripts/release-routes.json."""
    table=json.loads(Path(path).read_text())
    fam=table['families'][family]
    routes={}
    for g in fam.get('use',[]):
        routes.update(table['groups'][g])
    routes.update(fam.get('routes',{}))
    return {s:tuple(r) for s,r in routes.items() if r is not None}


def launch_route(log, system):
    """(emulator, core) of the last launch line for `system` (main.rs: "launch <system> <path> (emulator E, core C)")."""
    found=re.findall(r'^launch '+re.escape(system)+r' .*\(emulator ([^,]+), core ([^)]*)\)$',log,re.M)
    return found[-1] if found else None


def verify_volume_steps(values):
    # A displayed percentage changing is insufficient: the codec must follow,
    # and returning to a percentage must restore the same real attenuation.
    known={}
    for item in values:
        pct,raw=item['percent'],int(item['codec_raw'])
        assert 0<=raw<=63, f'invalid codec attenuation {raw}'
        for old_pct,old_raw in known.items():
            if pct==old_pct:
                assert raw==old_raw,'returning to a volume changed its gain'
            else:
                assert (pct-old_pct)*(raw-old_raw)<0,'volume keys did not change codec gain monotonically'
        known[pct]=raw
    return values


# Only enter subpages explicitly identified by the displayed A hint as Open.
# Changing a service is never justified by a translated/name substring match.
def may_open(frame, control):
    hint = dict(frame.hints).get('A', '')
    forbidden = re.search(r'reset|delete|remove|forget|install|restore|back.?up|sign|log.?out|password|pin\b|sleep|power|restart', control, re.I)
    return hint == 'Open' and not forbidden


class Remote:
    def __init__(self, host):
        self.abort_path = None
        self.temp = tempfile.TemporaryDirectory(prefix='brick-journey-ssh-')
        self.ssh = ['sshpass', '-f', str(Path.home()/'.config/pocket-brick/remote-password'),
                    'ssh', '-o', 'ConnectTimeout=8', '-o', 'ServerAliveInterval=5',
                    '-o', 'ServerAliveCountMax=3', '-o', 'PreferredAuthentications=password',
                    '-o', 'PubkeyAuthentication=no', '-o', 'ControlMaster=auto',
                    '-o', 'ControlPersist=30', '-o', 'ControlPath='+self.temp.name+'/sock', host]

    def run(self, command, data=None, timeout=20, check=True):
        if self.abort_path:
            command = 'test ! -e '+Q(self.abort_path)+' || exit 125; '+command
        p = subprocess.run(self.ssh+[command], input=data, capture_output=True, timeout=timeout)
        if check and p.returncode:
            raise subprocess.CalledProcessError(p.returncode, command, output=p.stdout, stderr=p.stderr)
        return p.stdout

    def text(self, command, **kw):
        return self.run(command, **kw).decode(errors='replace')

    def put(self, path, data):
        # Receive into RAM only; do not stream network data onto the SD card.
        device_transfer.upload(self.run, path, data)

    def get(self, path, destination, timeout=120):
        device_transfer.download(self.run, path, destination, timeout)

    def background(self, command, log, pidfile, errors=None):
        # Firmware BusyBox has no nohup applet. Ignore HUP before exec instead.
        stderr='2>'+Q(errors) if errors else '2>&1'
        self.run('(trap "" HUP; exec '+command+') </dev/null >'+Q(log)+' '+stderr+' & echo $! >'+Q(pidfile))

    def close(self):
        subprocess.run(self.ssh[:-1]+['-O', 'exit', self.ssh[-1]], capture_output=True, timeout=10)
        self.temp.cleanup()


class Journey:
    def __init__(self, args, remote):
        self.a, self.r = args, remote
        self.work = '/tmp/brick-journey-'+str(os.getpid())+'-'+str(int(time.time()))
        self.home = self.work+'/home'
        self.out = args.out
        self.out.mkdir(parents=True, exist_ok=False)
        (self.out/'host.pid').write_text(str(os.getpid())+'\n')
        self.results, self.metrics = [], {}
        self.original = None
        self.pre_files = {}
        self.armed = False
        self.created = False
        self.owner_watch = None
        self.input_watch_started = False
        self.start = time.monotonic()
        self.trace_path = self.out/'trace.log'

    def read(self, name):
        return self.r.text('cat '+Q(self.work+'/'+name)+' 2>/dev/null', check=False)

    def trace(self):
        self.trace_path.write_text(self.read('trace.log'))
        t = latency.Trace(str(self.trace_path), fresh=False)
        t.poll()
        return t.events

    def log(self):
        return self.read('ui.log')

    def record(self):
        # The live probe uses truncate+write. A concurrent read can see an empty
        # file; that is no rendered empty page and cannot prove missing focus.
        def complete():
            raw=self.read('nav.txt')
            return Frame(raw) if raw.strip() and raw.endswith('\n') else None
        return self.until(complete)

    def until(self, predicate, seconds=8):
        end = time.monotonic()+seconds
        while time.monotonic() < end:
            if time.monotonic()-self.start > 480:
                raise TimeoutError('journey budget reached: restoring with a minute reserved')
            value = predicate()
            if value:
                return value
            time.sleep(.08)
        raise TimeoutError('expected state did not arrive')

    def cmd(self, key):
        if key in ('power', 'powerdown', 'powerup'):
            raise ValueError('use the visible power menu for sleep tests; never send a Power key')
        if getattr(self, 'ui', None):
            status = self.r.text('cat '+Q(self.work+'/ui.status'))
            assert f'pid={self.ui}\t' in status, 'status belongs to another UI: ' + status
            if key == 'a':
                self.before_a = getattr(self, 'before_a', 0) + 1
                self.shot(f'before-a-{self.before_a:03d}')
        # A reboot replaces both the original PID and FIFO. Never send the next
        # journey key to the freshly started public UI.
        guard='test "$(cat /proc/sys/kernel/random/boot_id)" = '+Q(self.boot_id)+' || exit 125; '
        if getattr(self, 'work', None):
            guard += 'test ! -e '+Q(self.work+'/owner-abort')+' || exit 125; '
        self.r.run(guard+'printf "%s\\n" '+Q(key)+' >'+FIFO)

    def press(self, key, gap=.18):
        self.cmd(key)
        time.sleep(gap)
        return self.record()

    def shot(self, name):
        raw = self.r.run('SWAYSOCK=/tmp/pocket-ui/sway.sock BRICK_FB='+APP+'/bin/pocket-fb '+HW+'/usr/bin/grim -', timeout=8)
        target = self.out/(name+'.jpg')
        subprocess.run(['convert', '-', '-resize', '768x', '-quality', '82', str(target)], input=raw, check=True, capture_output=True, timeout=8)
        return target.name

    def step(self, name, action):
        result = {'step': name, 'status': 'FAIL'}
        try:
            detail = action()
            result.update(status='PASS', detail=detail)
        except Exception as e:
            result['detail'] = str(e)
        try:
            result['jpeg'] = self.shot(name)
        except Exception as e:
            result.update(status='FAIL', capture_error=str(e))
        self.results.append(result)
        self.flush()
        print(result['status'], name, result.get('detail', ''), flush=True)
        return result['status'] == 'PASS'

    def flush(self):
        (self.out/'result.json').write_text(json.dumps({'label': self.a.label, 'phase': self.a.phase,
            'metrics': self.metrics, 'steps': self.results}, indent=2, ensure_ascii=False)+'\n')

    def launch_script(self, env, target):
        # Never inherit a public status target, including when the owner exports it.
        env = dict(env, POCKETUI_STATUS=self.work+'/ui.status',
                   POCKETUI_DARK_FILE=self.work+'/ui.brightness')
        return ('#!/bin/sh\n'+''.join('export '+k+'='+Q(v)+'\n' for k,v in env.items())+'exec '+Q(target)+'\n').encode()

    def require_private_status(self):
        # Older installed UIs ignore the override and would still replace the owner's file.
        # This pocket-ui's ELF contains the env key only once its writer supports it.
        binary = getattr(self.a, 'binary', None)
        if binary:
            data = binary.read_bytes()
            supported = all(key in data for key in (b'POCKETUI_STATUS', b'POCKETUI_DARK_FILE'))
        else:
            supported = self.r.text('if grep -Fq POCKETUI_STATUS '+Q(APP+'/bin/pocket-ui')+
                                    ' && grep -Fq POCKETUI_DARK_FILE '+Q(APP+'/bin/pocket-ui')+
                                    '; then echo supported; fi').strip() == 'supported'
        if not supported:
            raise DeviceBusy('UI predates private status/brightness output; supply a newer --binary; no device files changed')

    def prepare(self):
        # The shared host lock is held by main before the first device contact.
        validate_night_args(self.a)
        version=self.r.text('cat '+APP+'/RELEASE').strip()
        if self.a.expect_version and version!=self.a.expect_version:
            raise DeviceBusy(f'installed {version}, expected {self.a.expect_version}; no device files changed')
        if getattr(self.a, 'phase', None) == 'sleep' and not getattr(self.a, 'owner_watch_binary', None):
            raise DeviceBusy('sleep sessions require --owner-watch-binary (device-side input restore across Wi-Fi loss)')
        self.original = int(self.r.text('pidof pocket-ui').strip())
        if self.r.text('pidof pocket-core retroarch', check=False).strip():
            raise DeviceBusy('owner game running; no device files changed')
        self.require_private_status()
        if getattr(self.a, 'night_soak', False):
            self.night_battery()
            self.night_owner_idle()
        self.r.run('mkdir '+Q(self.work))
        self.created = True
        self.owner_watch = OwnerWatch(self.r, self.work)
        self.owner_watch.start()
        self.r.run('if [ ! -e '+CFG+'/no-autosuspend ]; then touch '+CFG+'/no-autosuspend; touch '+self.work+'/owned-inhibitor; fi')
        self.r.run('if [ ! -e '+CFG+'/dev-ssh ]; then touch '+CFG+'/dev-ssh; touch '+self.work+'/owned-ssh; fi')
        self.env = dict(x.split('=', 1) for x in self.r.run('cat /proc/'+str(self.original)+'/environ').decode().split('\0') if '=' in x)
        self.identity = self.r.text('cat '+APP+'/VERSION; cat '+APP+'/RELEASE; cat /proc/sys/kernel/random/boot_id; cat /proc/uptime')
        self.metrics['tested_build']={'installed_release':version,
            'ui_sha256':hashlib.sha256(self.a.binary.read_bytes()).hexdigest() if self.a.binary else None,
            'core_sha256':hashlib.sha256(self.a.core.read_bytes()).hexdigest() if self.a.core else None,
            'source':'local ARM executables in RAM' if self.a.binary else 'installed application'}
        (self.out/'identity.txt').write_text(self.identity)
        self.boot_id=self.identity.splitlines()[2]
        self.owner_audio=self.env['HOME'].rstrip('/')+'/.asoundrc'
        self.protected=self.r.text('md5sum '+APP+'/bin/pocket-ui '+APP+'/bin/pocket-core '+Q(self.owner_audio))
        (self.out/'protected-before.md5').write_text(self.protected)
        (self.out/'power-before.txt').write_text(self.r.text('cat /sys/class/power_supply/*/uevent; cat /sys/class/thermal/thermal_zone*/temp; cat /proc/meminfo; command -v perf; command -v strace',check=False))
        # Save the full config except downloaded art. Never copy the owner's ROMs.
        backup = self.config_archive(self.out/'config-before.tar')
        (self.out/'config-before.tar').chmod(0o600)
        self.pre_files = file_map(backup)
        self.r.run('set -e; alsactl --file '+self.work+'/mixer-before store; cat /sys/class/speaker/mute >'+self.work+'/speaker-before; dmesg >'+self.work+'/kernel-before; md5sum /sys/fs/pstore/* >'+self.work+'/pstore-before')
        lights=' '.join('/sys/class/led_anim/'+name for name in NIGHT_LED_FILES) if getattr(self.a,'night_soak',False) else '/sys/class/led_anim/effect* /sys/class/led_anim/max_scale /sys/class/led_anim/frame_hex /sys/class/led_anim/anim_frames_enable'
        self.r.run('mkdir '+self.work+'/lights-before; for f in '+lights+'; do [ -r "$f" ] || continue; cat "$f" >'+self.work+'/lights-before/$(basename "$f"); done; '+APP+'/bin/brick-hw bl-get >'+self.work+'/backlight-before; cat '+HW+'/sys/class/backlight/panel/brightness >'+self.work+'/logical-light-before')
        if getattr(self.a,'night_soak',False):
            (self.out/'lights-before.tar').write_bytes(self.r.run('tar -cf - -C '+self.work+'/lights-before .'))

        for name in ('kernel-before','pstore-before'):
            (self.out/name).write_text(self.read(name))
        (self.out/'mixer-before.txt').write_text(self.r.text('amixer -c 0 contents'))
        clocks=self.r.text(CLOCK_SNAPSHOT)
        (self.out/'clocks-before.txt').write_text(clocks)
        self.r.put(self.work+'/clocks-before',clocks.encode())
        # Restore belongs to a device-side dead-man too, so losing SSH cannot leave
        # the owner's UI stopped or a guard alive. No wildcard cleanup of /tmp.
        restore = '''#!/bin/sh
W=$1
[ ! -e "$W/restored" ] || exit 0
touch "$W/stop"
if [ -r "$W/guard.pid" ]; then
 p=$(cat "$W/guard.pid")
 if [ -r /proc/$p/cmdline ] && tr '\\000' ' ' </proc/$p/cmdline | grep -Fq "$W/guard.sh"; then kill "$p" 2>/dev/null; fi
fi
[ ! -f "$W/ftrace-instance" ] || {
 t=$(cat "$W/ftrace-instance")
 echo 0 >"$t/tracing_on"
 echo 0 >"$t/events/sched/sched_wakeup/enable"
 rmdir "$t"
}
[ ! -f "$W/debugfs-mounted" ] || umount "$W/debug"
[ ! -f "$W/wifi.pid" ] || {
 p=$(cat "$W/wifi.pid")
 if [ -r /proc/$p/cmdline ] && tr '\\000' ' ' </proc/$p/cmdline | grep -Fq "$W/wifi.sh"; then kill -TERM "$p" 2>/dev/null; fi
}
[ ! -f "$W/wifi-radio" ] || {
 r=$(cat "$W/wifi-radio")
 [ ! -r "$W/wifi-soft-before" ] || cat "$W/wifi-soft-before" >"$r/soft"
}
# A dead-man also ends a private game and slider watcher if the host vanished.
# Only this session's exact private paths establish ownership.
for p in $(pidof pocket-core); do
 if [ -r /proc/$p/cmdline ] && tr '\\000' '\\n' </proc/$p/cmdline | grep -Fq "$W/.pocket-ui-test/"; then
  kill -TERM "$p" 2>/dev/null
 fi
done
[ ! -e "$W/slider.pid" ] || {
 p=$(cat "$W/slider.pid")
 if [ -r /proc/$p/environ ] && tr '\\000' '\\n' </proc/$p/environ | grep -Fxq "BRICK_STATE=$W/data"; then kill -TERM "$p" 2>/dev/null; fi
}
[ ! -e "$W/ui.pid" ] || {
 p=$(cat "$W/ui.pid")
 if [ -r /proc/$p/environ ] && tr '\\000' '\\n' </proc/$p/environ | grep -Fxq "POCKETUI_DATA=$W/data"; then kill -TERM "$p" 2>/dev/null; fi
}
sleep 1
if [ -p "$W/owner.fifo" ]; then rm -f /tmp/pocket-ui.in; mv "$W/owner.fifo" /tmp/pocket-ui.in; fi
''' + core_restore() + '''
alsactl --file "$W/mixer-before" restore
# CPU profiles can change while a game runs. Restore only the known policy
# files captured before our UI started, and only when their value changed.
''' + CLOCK_RESTORE + '''
''' + ('''# The mixer as it was (muted already): exactly, no forced level.
[ ! -r "$W/printk-before" ] || cat "$W/printk-before" >/proc/sys/kernel/printk
echo 0 >/sys/class/rtc/rtc0/wakealarm
[ ! -e "$W/bt-started" ] || BRICK_STATE="$W/data" sh "$W/bin/brick-bluetooth" stop
[ ! -e "$W/bt-store-new" ] || grep -q ' /var/lib/bluetooth ' /proc/mounts || rmdir /var/lib/bluetooth 2>/dev/null
[ ! -e "$W/bt-run-new" ] || [ -e /tmp/pocket-ui/bluetooth/mounted ] || rm -rf /tmp/pocket-ui/bluetooth
[ ! -e "$W/hci-before" ] || ! grep -q DOWN "$W/hci-before" || hciconfig hci0 down 2>/dev/null
n=0; while [ -d /tmp/brick-suspend.lock ] && [ "$n" -lt 30 ]; do sleep 1; n=$((n+1)); done
''' if self.a.phase=='sleep' else '') + 'kill -CONT '+str(self.original)+''' 2>/dev/null
''' + APP+'''/bin/brick-hw bl-set "$(cat "$W/backlight-before")"
cat "$W/logical-light-before" >''' + HW+'''/sys/class/backlight/panel/brightness
''' + (night_led_restore() if getattr(self.a,'night_soak',False) else '''# Restore the effect enable last, after colours and scale; readbacks can have a trailing newline.
for f in "$W/lights-before/"*; do
 [ -f "$f" ] || continue
 [ "$(basename "$f")" = effect_enable ] && continue
 cat "$f" >"/sys/class/led_anim/$(basename "$f")"
done
cat "$W/lights-before/effect_enable" >/sys/class/led_anim/effect_enable
''') + '''
cat "$W/speaker-before" >/sys/class/speaker/mute
# Persistent development access markers stay on the card.
touch "$W/restored"
'''
        self.r.put(self.work+'/restore.sh', restore.encode())
        guard = '''#!/bin/sh
W=$1; n=0
while [ ! -e "$W/stop" ] && [ "$n" -lt 500 ]; do
 echo 1 >/sys/class/speaker/mute
 amixer -q cset 'name=DAC volume' 0,0
 '''+APP+'''/bin/brick-hw bl-set 3
 '''+APP+'''/bin/brick-hw led-off
 sleep 1; n=$((n+1))
done
[ -e "$W/stop" ] || sh "$W/restore.sh" "$W"
'''
        if self.a.phase=='game':
            # Both paths off stop the codec clock, which blocks a silent dmix writer.
            guard=guard.replace(' sleep 1;', " amixer -q cset 'name=Headphone Switch' on\n amixer -q cset 'name=HpSpeaker Switch' off\n sleep 1;")
        if self.a.phase=='sleep':
            # Measured sound counters: the clock path ON (Headphone switched on, nothing switched off), silent by DAC 0 +
            # the amp's mute, written only when changed (each amp write is a kernel line, part of what is measured).
            # The backlight is the UI's: sleeping and waking it is what is tested.
            guard='''#!/bin/sh
W=$1; n=0
while [ ! -e "$W/stop" ] && [ "$n" -lt 500 ]; do
 [ "$(cat /sys/class/speaker/mute)" = 1 ] || echo 1 >/sys/class/speaker/mute
 amixer cget 'name=DAC volume' | grep -q ': values=0,0' || amixer -q cset 'name=DAC volume' 0,0
 amixer cget 'name=Headphone Switch' | grep -q ': values=on' || amixer -q cset 'name=Headphone Switch' on
 '''+APP+'''/bin/brick-hw led-off
 sleep 1; n=$((n+1))
done
[ -e "$W/stop" ] || sh "$W/restore.sh" "$W"
'''
        if self.a.phase == 'lights':
            guard = guard.replace(' '+APP+'/bin/brick-hw led-off\n', '')
        self.r.put(self.work+'/guard.sh', guard.encode())
        if getattr(self.a, 'owner_watch_binary', None):
            self.r.put(self.work+'/owner-watch', self.a.owner_watch_binary.read_bytes())
            self.r.run('chmod 700 '+self.work+'/owner-watch')
            self.r.background(self.work+'/owner-watch '+self.work+' 500', self.work+'/input-watch.log', self.work+'/input-watch.pid')
            self.input_watch_started = True
            self.r.abort_path = self.work+'/owner-abort'

        if getattr(self.a,'night_soak',False):
            # A spawned PID alone is not proof: an invalid ELF or a failed
            # input open would otherwise leave only the network watcher.
            self.until(lambda: self.r.text('p=$(cat '+self.work+'/input-watch.pid); '
                'kill -0 "$p" 2>/dev/null || exit 1; '
                'for n in 0 1 3; do found=0; for fd in /proc/$p/fd/*; do '
                '[ "$(readlink "$fd")" != /dev/input/event$n ] || found=1; done; '
                '[ "$found" = 1 ] || exit 1; done; echo ready',check=False).strip()=='ready',5)
            # Firmware without timeout may have no host watcher during backup.
            self.night_owner_idle()
        self.armed = True
        self.r.run('echo 1 >/sys/class/speaker/mute; amixer -q cset "name=DAC volume" 0,0')
        self.r.background('sh '+self.work+'/guard.sh '+self.work,self.work+'/guard.log',self.work+'/guard.pid')
        self.armed = True
        self.r.run('kill -0 $(cat '+self.work+'/guard.pid)')
        takeover=self.night_owner_guard() if getattr(self.a,'night_soak',False) else ''
        self.r.run('set -e; '+takeover+'kill -STOP '+str(self.original)+'; mv '+FIFO+' '+self.work+'/owner.fifo')
        # Leave the owner's sleep state alone. The scratch process starts with a
        # dim, awake hardware view; no Power event or original-UI restart needed.
        self.r.run('echo 3 >'+HW+'/sys/class/backlight/panel/brightness; '+APP+'/bin/brick-hw bl-set 3')
        # Preserve pre-existing core FIFOs/files by rename, including their inode.
        # They go back BEFORE any session-created scratch directory is removed.
        self.r.run('set -e; mkdir '+self.work+'/parked; for f in /tmp/pocket-core* /tmp/pocket-perf.lock; do [ -f "$f" ] || [ -p "$f" ] || continue; mv "$f" '+self.work+'/parked/; done; touch '+self.work+'/parked-ready')
        self.r.run('mkdir -p '+self.work+'/data/console-settings '+self.work+'/states '+self.work+'/sram '+self.work+'/home '+self.work+'/.pocket-ui-test/gb')
        rom = self.a.rom.read_bytes()
        assert 16384 <= len(rom) <= 4*1024*1024, 'supply a small, redistributable GB test cartridge'
        self.r.put(self.work+'/.pocket-ui-test/gb/Journey.gb', rom)
        self.r.run('cp '+Q(self.owner_audio)+' '+Q(self.home+'/.asoundrc')+'; touch '+self.work+'/data/no-autosuspend')
        self.r.put(self.work+'/data/console-settings/gb.json', b'{"rumble":"off"}\n')
        self.r.put(self.work+'/data/brick-keys.json',b'{"f1":"save","f2":"load"}\n')
        self.r.put(self.work+'/data/haptics.json', b'{"menu":false}\n')
        self.r.put(self.work+'/data/sounds.json', b'{"on":false}\n')
        self.r.put(self.work+'/data/leds.json',b'{"mode":"off"}\n')
        # The inhibitor only blocks deep sleep. A six-minute screen-on sample
        # must also disable light sleep in this private data directory.
        if self.a.phase=='sleep':
            # Power button: Sleep, nothing idle (only the presses sleep), no switch-off alarm of the UI's own.
            self.r.put(self.work+'/data/sleep.json',b'{"screen_off_secs":0,"sleep_after_min":0,"card_sleep_after_min":0,"off_after_min":0,"power_button":"sleep","hold":"menu"}\n')
        else:
            self.r.put(self.work+'/data/sleep.json',b'{"screen_off_secs":0,"sleep_after_min":0,"card_sleep_after_min":0,"off_after_min":0}\n')
        if self.a.phase == 'lights':
            self.r.put(self.work+'/data/sleep.json',b'{"screen_off_secs":30,"sleep_after_min":0,"card_sleep_after_min":0,"off_after_min":0}\n')
        # Release builds check after 60 s; development builds do not. Keep the
        # benchmark on the shelf in either case. The Updates page still performs
        # its real manual check in the network phase.
        self.r.put(self.work+'/data/update-hint.json',b'{"off":true}\n')
        self.r.put(self.work+'/systems.cfg', ('<systemList><system><name>gb</name><fullname>Game Boy</fullname><path>'+self.work+'/.pocket-ui-test/gb</path><extension>.gb</extension><command>pocket-core</command><platform>gb</platform><theme>gb</theme></system></systemList>').encode())
        if self.a.phase=='routes':
            self.route_games()
        core_target=APP+'/bin/pocket-core'
        if self.a.core:
            core_target=self.work+'/pocket-core'
            with self.a.core.open('rb') as stream:
                while chunk := stream.read(256*1024):
                    self.r.run('cat >>'+core_target,chunk)
                    time.sleep(.125)
            self.r.run('chmod 700 '+core_target)
        if self.a.binary:
            # Local ARM file -> RAM. Small bounded chunks avoid the WLAN/SD hazard.
            target=self.work+'/pocket-ui'
            with self.a.binary.open('rb') as stream:
                while chunk := stream.read(256*1024):
                    self.r.run('cat >>'+target, chunk)
                    time.sleep(.125)
            self.r.run('chmod 700 '+target)
        else:
            target=APP+'/bin/pocket-ui'
        env = {k:v for k,v in self.env.items() if k in ('PATH','LD_LIBRARY_PATH','WAYLAND_DISPLAY','SWAYSOCK','XDG_RUNTIME_DIR','POCKETUI_DEVICE','POCKETUI_HW_ROOT','POCKETUI_BACKLIGHT','POCKETUI_BATTERY','POCKETUI_POWER_KEY','POCKETUI_BRICK_STANDALONE','POCKETUI_TAILSCALED_SOCKET','POCKETUI_TAILSCALE','POCKETUI_TS_PROXY','BRICK_HW','BRICK_SLIDER_CFG','BRICK_SLIDER_MUTED','POCKET_CORE_SOFTWARE','BRICK_FB')}
        env.update(HOME=self.home, BRICK_STATE=self.work+'/data', POCKETUI_DATA=self.work+'/data',
                   POCKETUI_ES_SYSTEMS=self.work+'/systems.cfg', POCKETUI_STATES=self.work+'/states',
                   POCKET_CORE_SAVE_DIR=self.work+'/sram', POCKETUI_HOST_BIN=core_target,
                   POCKETUI_LANG='en', POCKETUI_TRACE=self.work+'/trace.log', TMPDIR=self.work,
                   POCKETUI_LOG=self.work+'/ui.log', POCKETUI_UPDATE_URL='https://pocketui.xyz/updates/brick/update.json')
        if self.a.phase not in ('perf','idle','perf-idle'):
            env['POCKETUI_NAV_PROBE']=self.work+'/nav.txt'
        if self.a.phase=='sleep':
            # This tree's suspend helpers (the installed card's systemctl refuses to suspend), and its start.sh console level.
            self.r.run('mkdir '+self.work+'/bin')
            for name in ('systemctl','brick-suspend','brick-bluetooth'):
                self.r.put(self.work+'/bin/'+name,(Path(__file__).resolve().parents[2]/'deploy/brick/hwroot/usr/bin'/name).read_bytes())
            self.r.run('chmod 700 '+self.work+'/bin/*; cat /proc/sys/kernel/printk >'+self.work+'/printk-before; echo 3 >/proc/sys/kernel/printk')
            env['PATH']=self.work+'/bin:'+env['PATH']
            env['BRICK_SUSPEND_LOG']=self.work+'/radios.log'
            if self.a.bt:
                # Bluetooth on for the session only, in the scratch data (its "on" marker and pairings stay there).
                # What a start makes that was not there (RAM): removed again by restore.sh, nothing else.
                self.r.run('W='+self.work+'; [ -e /var/lib/bluetooth ] || touch $W/bt-store-new; [ -e /tmp/pocket-ui/bluetooth ] || touch $W/bt-run-new; hciconfig hci0 | sed -n 3p >$W/hci-before')
                self.r.run('BRICK_STATE='+self.work+'/data sh '+self.work+'/bin/brick-bluetooth start && touch '+self.work+'/bt-started', timeout=70)
        if self.a.phase=='controls':
            self.r.put(self.work+'/silent-amixer',SILENT_AMIXER.encode())
            self.r.run('chmod 700 '+self.work+'/silent-amixer')
            env['BRICK_AMIXER']=self.work+'/silent-amixer'
            self.r.run('BRICK_STATE='+self.work+'/data BRICK_AMIXER='+self.work+'/silent-amixer '+HW+'/usr/bin/volume 20')
        if self.a.phase != 'first-start':
            self.r.put(self.work+'/data/settings.json', b'{"onboarded":true,"theme":"split","animations":"quick","motion":"off","art":"off","seen_version":"9.9.9"}\n')
        if self.a.phase in ('perf','idle','perf-idle'):
            # Same real library and look as the installed version, isolated writes.
            env['POCKETUI_ES_SYSTEMS']='/storage/.config/emulationstation/es_systems.cfg'
            settings=json.loads(self.pre_files.get('./settings.json', b'{}'))
            settings.update(onboarded=True,on_start='home',seen_version='9.9.9')
            self.theme=settings.get('theme','shelf')
            self.r.put(self.work+'/data/settings.json',(json.dumps(settings)+'\n').encode())
            seed_read_caches(self.r,CFG,self.work+'/data')
            self.metrics['read_caches']='existing identity, cover, screenshot, title and description caches; original timestamps preserved'
        self.r.put(self.work+'/launch.sh', self.launch_script(env, target))
        if self.a.cold:
            self.r.run('sync; echo 3 >/proc/sys/vm/drop_caches')
        self.r.background('sh '+self.work+'/launch.sh',self.work+'/ui.log',self.work+'/ui.pid')
        self.until(lambda: any(e['event']=='frame' for e in self.trace()), 20)
        time.sleep(.7)
        self.ui=int(self.read('ui.pid'))
        (self.out/'clocks-running.txt').write_text(self.r.text(CLOCK_SNAPSHOT))

    def config_archive(self, destination):
        # Materialize once: retries must resume the same archive, not a fresh tar
        # stream whose contents/headers may have changed during a disconnect.
        path = self.work+'/config-transfer.tar'
        self.r.run('set -e; cd '+CFG+'; find . -type f ! -path "./covers/*" ! -path "./game-descriptions/*" >'+Q(self.work+'/config-files')+'; tar -cf '+Q(path)+' -T '+Q(self.work+'/config-files'), timeout=60)
        self.r.get(path, destination)
        self.r.run('rm -f '+Q(path))
        return destination.read_bytes()

    def cleanup(self):
        self.r.abort_path = None
        owner_interrupted=False
        if getattr(self, 'owner_watch', None):
            self.owner_watch.stop()
            self.owner_watch = None
        if (getattr(getattr(self,'a',None),'night_soak',False) and getattr(self,'input_watch_started',False)
                and self.r.text('test -e '+self.work+'/owner-abort && echo abort',check=False).strip()=='abort'):
            owner_interrupted=True
            # The C watcher execs restore.sh locally on input. Its completion
            # flag is written last: never race that restore with host cleanup.
            deadline=time.monotonic()+45
            while time.monotonic()<deadline:
                try:
                    if self.r.text('test -e '+self.work+'/restored && echo restored',check=False,
                                   timeout=min(3,max(.1,deadline-time.monotonic()))).strip()=='restored':
                        break
                except subprocess.TimeoutExpired:
                    pass
                time.sleep(.2)
            else:
                raise TimeoutError('owner-input restore did not finish; leaving scratch untouched')
        if not self.armed:
            if self.created:
                if getattr(self,'input_watch_started',False):
                    # Do not leave a C watcher pointing at deleted scratch.
                    self.r.run('touch '+self.work+'/stop; p=$(cat '+self.work+'/input-watch.pid); '
                        'if [ -r /proc/$p/cmdline ] && tr "\\000" " " </proc/$p/cmdline | grep -Fq '+
                        Q(self.work+'/owner-watch')+'; then kill "$p"; fi')
                    self.until(lambda: self.r.text('p=$(cat '+self.work+'/input-watch.pid); '
                        'if [ ! -r /proc/$p/cmdline ] || ! tr "\\000" " " </proc/$p/cmdline | grep -Fq '+
                        Q(self.work+'/owner-watch')+'; then echo gone; fi',check=False).strip()=='gone',5)
                self.r.run('rm -rf '+Q(self.work))
                self.created=False
            return
        self.check_boot()
        # A game is ours only when /proc names this session's private ROM.
        self.r.run('for p in $(pidof pocket-core); do if tr "\\000" "\\n" </proc/$p/cmdline | grep -Fq '+Q(self.work+'/.pocket-ui-test/')+'; then [ ! -p /tmp/pocket-core.cmd ] || echo "quit nosave" >/tmp/pocket-core.cmd; fi; done; true', timeout=10)
        time.sleep(1)
        # Normally the owner is stopped; after an input restore it can already
        # be changing settings. Observe those changes without overwriting them.
        # No directory is removed and no unknown "extra" file is ever deleted.
        restored=[]
        try:
            current=file_map(self.config_archive(self.out/'config-compare.tar'))
            if not owner_interrupted:
                for name,body in self.pre_files.items():
                    if current.get(name)!=body and name not in ('./dev-ssh','./no-autosuspend'):
                        self.r.put(self.work+'/restore-file',body)
                        self.r.run('cp '+self.work+'/restore-file '+Q(CFG+'/'+name))
                        restored.append(name)
            after_files=file_map(self.config_archive(self.out/'config-compare.tar'))
            marker_names={'./no-autosuspend','./dev-ssh'}
            changed=sorted(k for k in self.pre_files.keys()|after_files.keys() if self.pre_files.get(k)!=after_files.get(k) and k not in marker_names)
        finally:
            self.r.run('touch '+self.work+'/stop; p=$(cat '+self.work+'/guard.pid); if [ -r /proc/$p/cmdline ] && tr "\\000" " " </proc/$p/cmdline | grep -Fq '+Q(self.work+'/guard.sh')+'; then kill "$p"; fi; sh '+self.work+'/restore.sh '+self.work, timeout=90 if self.a.phase=='sleep' else 15)
        self.r.run('kill -0 '+str(self.original)+'; test -p '+FIFO+'; test -e '+self.work+'/restored')
        if getattr(self.a, 'owner_watch_binary', None):
            self.until(lambda: self.r.text('p=$(cat '+self.work+'/input-watch.pid); test ! -e /proc/$p && echo gone', check=False).strip() == 'gone', 5)

        for name in ('ui.log','trace.log','nav.txt','guard.log','kernel-before','pstore-before'):
            (self.out/name).write_text(self.read(name))
        self.metrics['startup_steps_ms']=latency.startup_steps(str(self.out/'ui.log'))
        (self.out/'kernel-after').write_text(self.r.text('dmesg'))
        (self.out/'power-after.txt').write_text(self.r.text('cat /sys/class/power_supply/*/uevent; cat /sys/class/thermal/thermal_zone*/temp; cat /proc/meminfo',check=False))
        guard=int(self.read('guard.pid'))
        alive=self.r.text('test ! -e /proc/'+str(guard)+' && echo gone', check=False).strip()=='gone'
        restore={'comparison':'owner resumed after physical input; later changes left intact' if owner_interrupted else 'restored files hashed while original UI stopped; normal logging resumes afterwards',
                 'owner_interrupted':owner_interrupted,'owner_activity_config_changes':changed if owner_interrupted else [],
                 'config_differences':[] if owner_interrupted else changed,'guard_pid':guard,'guard_gone':alive,
                 'restored_files':restored,
                 'original_ui_pid':self.original,'installed_version':self.r.text('cat '+APP+'/RELEASE').strip()}
        protected_after=self.r.text('md5sum '+APP+'/bin/pocket-ui '+APP+'/bin/pocket-core '+Q(self.owner_audio))
        (self.out/'protected-after.md5').write_text(protected_after)
        restore['protected_files_unchanged']=protected_after==self.protected
        clocks_after=self.r.text(CLOCK_SNAPSHOT)
        (self.out/'clocks-after.txt').write_text(clocks_after)
        restore['cpu_policy_unchanged']=clocks_after==(self.out/'clocks-before.txt').read_text()
        end_state=self.r.text("cat /proc/"+str(self.original)+"/stat; cat /sys/class/speaker/mute; "+APP+"/bin/brick-hw bl-get; amixer cget 'name=DAC volume'; amixer cget 'name=HpSpeaker Switch'; amixer cget 'name=Headphone Switch'; pidof pocket-core retroarch; "+APP+"/bin/brick-hw led-info",check=False)
        (self.out/'end-state.txt').write_text(end_state)
        restore['owner_ui_running']=end_state.split(') ',1)[1].split()[0] not in ('T','Z','X')
        mixer_before=self.out/'mixer-before.txt'
        if mixer_before.exists():
            mixer_after=self.r.text('amixer -c 0 contents')
            (self.out/'mixer-after.txt').write_text(mixer_after)
            restore['mixer_control_differences_except_night_DAC']=mixer_differences(mixer_before.read_text(),mixer_after)
        if getattr(self.a,'night_soak',False):
            differences=self.r.text('for f in '+self.work+'/lights-before/*; do n=$(basename "$f"); '
                '[ "$(tr -d "\\000" <"$f")" = "$(tr -d "\\000" </sys/class/led_anim/$n)" ] || echo "$n"; done')
            restore['light_control_differences']=differences.splitlines()
        (self.out/'restore.json').write_text(json.dumps(restore,indent=2)+'\n')
        if not owner_interrupted:
            assert not restore.get('mixer_control_differences_except_night_DAC',[]),'ALSA route/gain controls were not restored'
            assert not restore.get('light_control_differences',[]),'LED controls were not restored: '+str(restore.get('light_control_differences'))
            assert not changed, f'configuration changed: {changed}; backup kept, scratch retained'
        assert alive, 'guard still alive'
        assert restore['owner_ui_running'],'original UI did not resume'
        assert restore['protected_files_unchanged'],'installed binaries or audio configuration changed'
        assert owner_interrupted or restore['cpu_policy_unchanged'],'CPU policy was not restored'
        assert not self.r.text('if [ -d '+self.work+'/parked ]; then ls -A '+self.work+'/parked; fi').strip(),'a pre-existing file is still parked; refusing cleanup'
        trace_left=self.r.text('if [ -f '+self.work+'/ftrace-instance ]; then t=$(cat '+self.work+'/ftrace-instance); [ ! -d "$t" ] || echo trace-present; fi; awk '+Q('$2=="'+self.work+'/debug" {print "debugfs-mounted"}')+' /proc/mounts')
        assert not trace_left.strip(),'private trace/debugfs still present; scratch retained for cleanup'
        # This exact directory was created by this instance. Never delete extras
        # based on a comparison with an inventory of somebody else's files.
        self.r.run('rm -rf '+Q(self.work))
        self.armed=False
        self.created=False

    def perf(self):
        ev=self.trace()
        first=next(e for e in ev if e['event']=='frame')
        start=next(e for e in ev if e['event']=='ui-start')
        self.metrics['process_to_first_frame_ms']=(first['t']-start['t'])/1000
        self.step('01-shelf',lambda: 'real scratch shelf presented')
        # A held D-pad creates the normal repeat events in the input supervisor.
        # Evdev ABS_HAT0Y, release always follows in finally.
        t0=int(self.r.text("awk '{printf \"%.0f\",$1*1000000}' /proc/uptime"))
        axis=16 if self.theme in ('cabinet','shelf','cards','big') else 17
        try:
            self.r.run('cat >/dev/input/event3', events(axis, True, 3))
            time.sleep(self.a.hold_seconds)
        finally:
            self.r.run('cat >/dev/input/event3', events(axis, False, 3))
        button='Right' if axis==16 else 'Down'
        def measured():
            try: return held_metrics(self.trace(),self.ui,button,t0)
            except StopIteration: return None
        self.metrics['held_dpad']=self.until(measured,3)
        self.metrics['held_dpad'].update(direction=button.lower(),look=self.theme)
        def held():
            assert self.metrics['held_dpad']['frames']>=3,'held D-pad produced too few real frames to measure'
            return self.metrics['held_dpad']
        self.step('02-held-dpad',held)
        def open_settings():
            self.timed_press('start',('settings',),'settings_open_ms')
            self.timed_press('b',latency.SHELF,'settings_close_ms')
            return self.metrics['settings_open_ms']
        self.step('03-settings-time',open_settings)
        def details():
            item=self.select_trace(lambda s:s.startswith(('game:','system:')))
            if item.get('sel','').startswith('system:'):
                self.timed_press('a',('games',),'open_system_ms')
                self.select_trace(lambda s:s.startswith('game:'))
            self.timed_press('x',('card',),'details_open_ms')
            return self.metrics['details_open_ms']
        self.step('04-details-time',details)

    def timed_press(self, key, screen, name):
        count=max((e.get('n',0) for e in self.trace() if e['event']=='input'),default=0)
        self.cmd(key)
        def arrived():
            ev=self.trace()
            inputs=[e for e in ev if e['event']=='input' and e.get('down') and e.get('n',0)>count and e['pid']==self.ui]
            if not inputs:
                return None
            inp=inputs[0]
            frames=[e for e in ev if e['event']=='frame' and e['pid']==self.ui and e.get('in',0)>=inp['n'] and e['screen'] in screen]
            if frames:
                self.metrics[name]=(frames[0]['t']-inp['t'])/1000
                return frames[0]
        return self.until(arrived,12)

    def first_start(self):
        def sees(text):
            return self.until(lambda: text in self.record().text())
        def advance(key,text):
            self.press(key)
            sees(text)
            return self.record().title()
        self.step('01-welcome',lambda: sees('Welcome'))
        self.step('02-wifi',lambda: advance('a','Wi-Fi'))
        # D-pad only to the displayed Continue row, never activate a network row.
        def wifi_continue():
            self.focus('Continue')
            self.press('a')
            self.until(lambda:any(s in self.record().text() for s in ('Your games','Several time zones here','Settings › System › Advanced › Time has the rest.')),15)
            f=self.record()
            if 'Several time zones here' in f.text():
                self.press('b')
                self.focus('Continue')
                self.press('a')
            elif 'Your games' not in f.text():
                self.press('a')
            sees('Your games')
            return 'Wi-Fi service left unchanged; first start advanced'
        self.step('03-your-games',wifi_continue)
        self.step('04-look',lambda: advance('a','How your games stand'))
        def finish():
            self.press('a')
            self.until(lambda: any(e['event']=='frame' and e.get('screen') in latency.SHELF for e in self.trace()))
            saved=json.loads(self.read('data/settings.json'))
            assert saved['onboarded'], 'first start did not persist completion'
            return 'scratch setup finished and persisted'
        self.step('05-first-shelf',finish)

    def focus(self, name, limit=50):
        wanted=re.compile(name,re.I)
        # Enumerate full list, including offscreen rows. No A/Left/Right here.
        for _ in range(limit):
            f=self.record()
            if f.focused() and wanted.search(f.focused()):
                return f
            self.press('down')
        raise AssertionError(f'row {name!r} not reachable; focus {self.record().focused()!r}')

    def route_games(self):
        """Route starts (docs/DEVICE-TESTS.md "Emulator routes on hardware"): the card's own es_systems.cfg with every
        table system's folder moved to this session's .pocket-ui-test, holding a link to the smallest game of the card's
        folder under a new name (no save state, Continue moment or per-game choice of the owner's decides the route; saves
        and states go to the session's private folders). Links only: nothing of the owner's is copied or changed."""
        self.route_want=route_table(self.a.routes,self.a.family)
        want=[s for s,(emu,_,_) in self.route_want.items() if emu=='pocket-core' and (not self.a.systems or s in self.a.systems.split(','))]
        es=self.r.text('cat '+APP+'/es_systems.cfg')
        self.route_plan={}
        for system in want:
            folder='/mnt/SDCARD/Roms/'+system
            block=re.search(r'<system>(?:(?!</system>).)*<name>'+re.escape(system)+r'</name>.*?</system>',es,re.S)
            if not block:
                self.route_plan[system]=(None,'no such system in the card\'s es_systems.cfg'); continue
            exts=(re.search(r'<extension>(.*?)</extension>',block.group(0),re.S) or re.search('(x)','x')).group(1).split()
            pick=self.r.text('cd '+Q(folder)+' 2>/dev/null && ls -l | awk \'$1 ~ /^-/ && $5 > 16384 {print $5 "\t" substr($0, index($0, $9))}\' | sort -n',check=False)
            game=None
            for line in pick.splitlines():
                size,_,name=line.partition('\t')
                if any(name.endswith(e) for e in exts if e.lower() not in ('.cue','.gdi','.m3u','.ccd') and e not in ('.CUE','.GDI','.M3U','.CCD')):
                    game=name; break
            tracks=[]
            if game is None:
                # A disc sheet: the sheet under the new name, the files it names under their own beside it.
                # (in the system's folder or one folder down, where disc games often sit with their tracks)
                sheets=[l[2:] if l.startswith('./') else l for l in self.r.text('cd '+Q(folder)+' 2>/dev/null && find . -maxdepth 2 -type f \\( -iname "*.cue" -o -iname "*.gdi" \\) ! -name "._*"',check=False).splitlines()]
                for sheet in sorted(sheets):
                    text=self.r.text('cat '+Q(folder+'/'+sheet),check=False)
                    names=re.findall(r'^\s*FILE\s+"([^"]+)"',text,re.M|re.I) if sheet.lower().endswith('.cue') else \
                        [l.split()[4] for l in text.splitlines()[1:] if len(l.split())>=5]
                    here=os.path.dirname(sheet)
                    if names and all(self.r.text('[ -f '+Q(folder+'/'+os.path.join(here,n))+' ] && echo y; true').strip() for n in names):
                        game,tracks=sheet,[os.path.join(here,n) for n in names]; break
            if game is None:
                self.route_plan[system]=(None,'no game (single file or complete disc sheet) in '+folder); continue
            link=self.work+'/.pocket-ui-test/'+system+'/pocketcheck'+os.path.splitext(game)[1].lower()
            self.r.run('mkdir -p '+Q(os.path.dirname(link))+'; ln -s '+Q(folder+'/'+game)+' '+Q(link)+''.join(
                '; ln -s '+Q(folder+'/'+t)+' '+Q(os.path.dirname(link)+'/'+os.path.basename(t)) for t in tracks))
            es=es.replace(block.group(0),re.sub(r'<path>.*?</path>','<path>'+self.work+'/.pocket-ui-test/'+system+'</path>',block.group(0)))
            self.route_plan[system]=(link,game)
        self.r.put(self.work+'/systems.cfg',es.encode())
        self.r.put(self.work+'/data/console-settings/gb.json', b'{"rumble":"off"}\n')
        for system in want:
            self.r.put(self.work+'/data/console-settings/'+system+'.json', b'{"rumble":"off"}\n')

    def routes(self):
        hold=self.a.route_seconds
        for system,(link,game) in self.route_plan.items():
            def start(system=system,link=link,game=game):
                if link is None:
                    raise AssertionError(game)
                emu,core,_=self.route_want[system]
                mark=len(self.log())
                before=max((e['t'] for e in self.trace()),default=0)
                self.cmd('play '+system+' '+link)
                self.until(lambda: game_frame(self.trace(),before),40)
                got=launch_route(self.log()[mark:],system)
                pid=self.r.text('for p in $(pidof pocket-core); do tr "\\000" "\\n" </proc/$p/cmdline | grep -Fq '+Q(self.work+'/.pocket-ui-test/')+' && echo $p; done; true').split()
                loaded=sorted(set(re.findall(r'[^/\s]+_libretro\.so',self.r.text('cat /proc/'+pid[0]+'/maps',check=False)))) if pid else []
                time.sleep(hold)
                alive=bool(self.r.text('[ -d /proc/'+pid[0]+' ] && echo yes; true').strip()) if pid else False
                self.r.run('[ ! -p /tmp/pocket-core.cmd ] || echo "quit nosave" >/tmp/pocket-core.cmd')
                self.until(lambda: not self.r.text('for p in $(pidof pocket-core); do tr "\\000" "\\n" </proc/$p/cmdline | grep -Fq '+Q(self.work+'/.pocket-ui-test/')+' && echo $p; done; true').strip(),20)
                self.metrics.setdefault('routes',{})[system]={'expected':[emu,core],'launch':got,'loaded':loaded,'game':game}
                assert got==(emu,core),f'launch line says {got}, the table {emu}/{core}'
                assert core+'_libretro.so' in loaded,f'pocket-core loaded {loaded}, not {core}_libretro.so'
                assert alive,f'the game ended by itself within {hold} s'
                return f'{emu}/{core} launched and loaded ({game}), {hold} s, quit without saving'
            self.step('route-'+system,start)

    def game(self):
        self.step('01-shelf',lambda: 'scratch Game Boy cartridge on shelf')
        if not self.step('02-game',self.launch_game):
            return
        self.game_rest()

    def launch_game(self):
        item=self.select_trace(lambda selected:selected.startswith(('system:gb','game:gb/')))
        if item.get('sel','').startswith('system:'):
            self.timed_press('a',('games',),'game_system_open_ms')
            self.select_trace(lambda selected:selected.startswith('game:gb/'))
        before=max((e['t'] for e in self.trace()),default=0)
        self.cmd('a')
        time.sleep(.3)
        fr=self.until(lambda: game_frame(self.trace(),before),25)
        confirmations=[e for e in self.trace() if e['pid']==self.ui and e['event']=='input' and e.get('down') and e['t']>before]
        if confirmations:self.metrics['game_confirm_to_frame_ms']=(fr['t']-confirmations[-1]['t'])/1000
        launches=[e for e in self.trace() if e['t']>before and e['event']=='launch']
        if launches:
            self.metrics['game_start_ms']=(fr['t']-launches[0]['t'])/1000
        return 'actual pocket-core first game frame'

    def game_rest(self):
        def pause():
            self.timed_press('home',('menu',),'pause_open_ms')
            return self.metrics['pause_open_ms']
        if not self.step('03-pause',pause):
            return
        def save():
            # Non-Retro pause rows have no nav focus marker on public 0.3.0.
            # A freshly opened menu selects Continue; one Down is the painted Save.
            assert 'Save' in self.record().text(),'pause has no Save row'
            self.press('down')
            self.press('a')
            self.until(lambda: 'saved '+self.work+'/states/gb/Journey.pstate' in self.log())
            return 'menu Save wrote a private moment'
        if not self.step('04-save',save):
            return
        def quit_game():
            self.timed_press('home',('menu',),'pause_again_ms')
            assert 'Save & quit' in self.record().text(),'pause has no Save & quit row'
            # Up wraps from the freshly opened Continue row to Quit.
            self.press('up')
            self.timed_press('a',latency.SHELF,'return_to_shelf_ms')
            self.until(lambda: 'pstate.auto' in self.log() and 'saved ' in self.log())
            return self.metrics['return_to_shelf_ms']
        if not self.step('05-quit',quit_game):
            return
        def resume():
            # Continue is the newly created recent at the top of Home.
            for _ in range(4): self.press('b')
            self.select_trace(lambda s:s.startswith('recent:') and 'Journey' in s)
            before=max(e['t'] for e in self.trace())
            self.cmd('a')
            fr=self.until(lambda: game_frame(self.trace(),before),20)
            inputs=[e for e in self.trace() if e['event']=='input' and e.get('down') and e['t']>before]
            if inputs: self.metrics['continue_ms']=(fr['t']-inputs[0]['t'])/1000
            self.until(lambda: '\nresumed' in self.log())
            return 'Continue loaded the auto moment and resumed'
        if not self.step('06-continue',resume):
            return
        def hotkey(code,pattern):
            mark=len(self.log())
            self.r.run('cat >/dev/input/event3',events(code)+events(code,False))
            self.until(lambda: pattern in self.log()[mark:])
            return f'evdev {code}: {pattern}'
        self.step('07-f1-save',lambda:hotkey(317,'saved '))
        self.step('08-f2-load',lambda:hotkey(318,'loaded '))

    # --- Power button: Sleep (docs/TRIMUI-BRICK-SLEEP.md) -------------------------------------------------------------
    def audio_sample(self):
        mark=len(self.log())
        self.r.run('echo "audio stats" >/tmp/pocket-core.cmd')
        line=self.until(lambda: next((l for l in self.log()[mark:].splitlines() if l.startswith('audio sample ')),None),8)
        return json.loads(line.split('audio sample ',1)[1])

    def kernel_since(self):
        """Kernel lines newer than the last call (by their time stamps; the owner's log is never cleared)."""
        new,last=[],self.kernel_mark
        for line in self.r.text('dmesg').splitlines():
            m=re.match(r'\[\s*([0-9.]+)\]',line)
            if m and float(m.group(1))>self.kernel_mark:
                new.append(line); last=max(last,float(m.group(1)))
        self.kernel_mark=last
        return '\n'.join(new)

    def reach(self, command, seconds):
        """Wi-Fi (and so SSH) is down around a suspend: retried until the deadline."""
        end=time.monotonic()+seconds
        while True:
            try:
                return self.r.text(command,timeout=10)
            except subprocess.CalledProcessError as e:
                # SSH transport loss is expected around suspend. Never retry an
                # owner-abort (125), a boot guard, or a real remote command error.
                if e.returncode != 255 or time.monotonic()>end: raise
                time.sleep(2)
            except subprocess.TimeoutExpired:
                if time.monotonic()>end: raise
                time.sleep(2)

    def night_owner_guard(self):
        # Included in the SIGSTOP command: no extra SSH round trip separates
        # the final owner-state check from taking the screen.
        guard='''test ! -e '''+Q(self.work+'/owner-abort')+''' || exit 125
status=$(cat /tmp/pocket-ui.status) || exit 125
tab=$(printf '\\t')
for field in pid='''+str(self.original)+''' sleep=light game=none cover=none; do
 case "$tab$status$tab" in *"$tab$field$tab"*) ;; *) exit 125 ;; esac
done
place=$(printf '%s' "$status" | tr '\\t' '\\n' | sed -n 's/^place=//p')
case "$place" in shelf:*) ;; *) exit 125 ;; esac
test "$(pidof pocket-ui)" = '''+str(self.original)+''' || exit 125
test -z "$(pidof pocket-core retroarch)" || exit 125
test "$('''+APP+'''/bin/brick-hw bl-get)" = 0 || exit 125
test "$(cat '''+HW+'''/sys/class/backlight/panel/brightness)" = 0 || exit 125
'''
        if getattr(self,'boot_id',None):
            guard+='test "$(cat /proc/sys/kernel/random/boot_id)" = '+Q(self.boot_id)+' || exit 125\n'
        return guard

    def night_owner_idle(self):
        try:
            self.r.run(self.night_owner_guard())
        except subprocess.CalledProcessError as e:
            raise DeviceBusy('owner is not on an unchanged dark shelf; refusing night takeover') from e

    def night_battery(self):
        values=self.r.text('for f in /sys/class/power_supply/*/capacity; do [ ! -r "$f" ] || cat "$f"; done').split()
        assert values and all(value.isdigit() for value in values), 'battery capacity unavailable; refusing unattended work'
        percent=min(map(int,values))
        assert 20<=percent<=100, f'battery at {percent}%; stopping night session'
        return percent

    def night_health(self, i, stage):
        self.check_boot()
        now=self.r.text('dmesg')
        pstore=self.r.text('md5sum /sys/fs/pstore/*')
        (self.out/f'cycle-{i}-kernel-{stage}.txt').write_text(now)
        (self.out/f'cycle-{i}-pstore-{stage}.txt').write_text(pstore)
        # Write evidence before any assertion so even a failed cycle is reviewable.
        percent=self.night_battery()
        assert pstore==self.read('pstore-before'), 'pstore changed during night cycle'
        health=night_kernel_health(kernel_delta(self.read('kernel-before'),now))
        assert not fatal_log_lines(self.log()), 'application failure during night cycle'
        return dict(health,boot_id=self.boot_id,battery_percent=percent)

    def night_wake(self, i):
        # Do not send wake, clamp or write either backlight here: this check must
        # expose a black LCD even when the UI claims to be awake and paints fine.
        real=self.r.text(APP+'/bin/brick-hw bl-get').strip()
        logical=self.r.text('cat '+HW+'/sys/class/backlight/panel/brightness').strip()
        lcd=self.r.text('cat /sys/class/disp/disp/attr/sys')
        status=self.r.text('cat '+Q(self.work+'/ui.status'))
        (self.out/f'cycle-{i}-lcd.txt').write_text(lcd)
        (self.out/f'cycle-{i}-status.txt').write_text(status)
        (self.out/f'cycle-{i}-backlight.json').write_text(json.dumps({'real':real,'logical':logical})+'\n')
        assert real.isdigit() and logical.isdigit() and int(real)>0 and int(logical)>0, f'wake backlight is dark/unreadable: real={real}, logical={logical}'
        assert max(int(real),int(logical))<=25, f'wake backlight exceeds night 10% limit: real={real}, logical={logical}'
        fields=dict(field.split('=',1) for field in status.strip().split('\t') if '=' in field)
        assert fields.get('pid')==str(self.ui) and fields.get('sleep')=='awake', 'wake status is not our awake UI: '+status
        assert fields.get('place','').startswith(('pause:','shelf:')) and fields.get('cover')=='none', 'no pause or shelf after wake: '+status
        return {'real':int(real),'logical':int(logical)}

    def night_dark(self):
        self.cmd('dark')
        def dark():
            status=self.r.text('cat '+Q(self.work+'/ui.status'))
            return ('sleep=light' in status and self.r.text(APP+'/bin/brick-hw bl-get').strip()=='0'
                    and self.r.text('cat '+HW+'/sys/class/backlight/panel/brightness').strip()=='0')
        self.until(dark,5)

    def night_awake(self):
        self.cmd('wake')
        self.until(lambda: 'sleep=awake' in self.r.text('cat '+Q(self.work+'/ui.status')),5)

    COUNTERS=(('xrun',('backend','alsa','xrun_errors')),('write_errors',('backend','alsa','write_errors')),
              ('recoveries',('backend','alsa','recover_calls')),('write_failures',('backend','write_failures')),
              ('underruns',('queue','playing_underruns')),('missing',('queue','playing_missing_frames')),
              ('dropped',('queue','dropped_frames')))

    def counters(self, sample):
        out={}
        for name,path in self.COUNTERS:
            v=sample
            for k in path: v=(v or {}).get(k)
            if getattr(self.a,'night_soak',False):
                assert isinstance(v,int) and not isinstance(v,bool) and v>=0, 'sound counter unavailable: '+name
            out[name]=v or 0
        return out

    def lights(self):
        def output():
            # This BSP pads frame_hex reads with NUL bytes between its printed zero groups.
            # NUL is not an illuminated channel; retain and reject every nonzero colour digit.
            return self.r.text('for n in effect_enable max_scale anim_frames_enable frame_hex; do printf "%s=" "$n"; cat /sys/class/led_anim/$n; done').replace('\0', '')
        default = output()
        assert 'effect_enable=0' in default and 'max_scale=0' in default, default
        self.metrics['default_lights'] = default
        self.step('01-default-lights-off', lambda: default)
        self.timed_press('start', ('settings',), 'settings_open_ms')
        for row in ('^Sound & feel$', '^Lights & buttons$'):
            self.focus(row)
            self.settings_press('a')
        self.focus('^Lights$')
        self.press('right')
        self.until(lambda: 'max_scale=0' not in output(), 5)
        colour = output()
        for row, expected in [('^F1 button', 'load'), ('^F2 button', 'screenshot')]:
            self.focus(row)
            self.press('right')
            saved = json.loads(self.read('data/brick-keys.json'))
            assert saved['f1' if 'F1' in row else 'f2'] == expected, saved
        self.step('02-shortcut-choices-saved', lambda: self.read('data/brick-keys.json'))
        if not self.a.key_probe:
            raise ValueError('lights/keys evidence requires --key-probe')
        self.r.put(self.work+'/key-probe', self.a.key_probe.read_bytes())
        self.r.run('chmod 700 '+self.work+'/key-probe')
        def probe():
            env='POCKETUI_DEVICE=brick POCKETUI_BRICK_STANDALONE=1 '
            migrated=self.r.text(env+self.work+'/key-probe /dev/input/event3 '+self.work+'/no-old-key-file')
            changed=self.r.text(env+self.work+'/key-probe /dev/input/event3 '+self.work+'/data')
            assert 'configured f1=Save f2=Load' in migrated, migrated
            assert 'configured code=317 actions=[Save]' in migrated and 'configured code=318 actions=[Load]' in migrated, migrated
            assert 'configured f1=Load f2=Screenshot' in changed, changed
            assert 'configured code=317 actions=[Load]' in changed and 'configured code=318 actions=[Screenshot]' in changed, changed
            (self.out/'key-probe.txt').write_text(migrated+'\n'+changed)
            return changed
        self.step('03-production-decoder-keeps-and-changes-actions',probe)
        saved=self.read('data/leds.json')
        self.until(lambda: 'sleep=light' in self.r.text('cat '+Q(self.work+'/ui.status')),45)
        dark=output()
        assert 'effect_enable=0' in dark and 'max_scale=0' in dark and 'anim_frames_enable=0' in dark,dark
        assert not any(c not in '0 \n\r' for c in dark.split('frame_hex=',1)[1]), dark
        self.metrics['standby_lights']=dark
        self.step('04-idle-lights-off',lambda:dark)
        self.cmd('wake')
        self.until(lambda: 'sleep=awake' in self.r.text('cat '+Q(self.work+'/ui.status')),5)
        self.until(lambda: output()==colour,5)
        assert self.read('data/leds.json')==saved, 'screen off changed the saved light preference'
        self.step('05-colour-restored-after-wake',lambda:output())

    def sleep_cycle(self, i):
        night=getattr(self.a,'night_soak',False)
        if night:
            before_health=self.night_health(i,'before')
            # The previous sample ended dark. This wake only prepares the next
            # transition; the RTC wake below is measured before any such input.
            self.night_awake()
        alarm=self.a.alarm_seconds if not self.a.physical else 120
        now=int(self.r.text('cat /sys/class/rtc/rtc0/since_epoch').strip())
        # Tests only: an RTC alarm, so the Brick can never stay asleep without a press.
        self.r.run(f'echo {now+alarm} >/sys/class/rtc/rtc0/wakealarm')
        mark=len(self.log())
        if self.a.physical:
            print(f'cycle {i}: PRESS POWER (sleep), wait about 5 s, PRESS POWER again (wake)',flush=True)
            self.until(lambda: 'sleep: power key' in self.log()[mark:],180)
        else:
            self.cmd('powermenu')
            self.until(lambda: 'Sleep' in self.record().text(), 10)
            self.focus('^Sleep$')
            self.shot(f'cycle-{i}-sleep-menu')
            status = self.r.text('cat '+Q(self.work+'/ui.status'))
            assert 'cover=power' in status and f'pid={self.ui}\t' in status, status
            self.cmd('a')
        self.until(lambda: 'sleep: suspending' in self.log()[mark:],15)
        t0=time.monotonic()
        text=lambda: self.reach('cat '+Q(self.work+'/ui.log'),alarm+90)[mark:]
        log=''
        while 'sleep: awake on the Brick; the pause menu' not in log:
            assert time.monotonic()-t0<alarm+90,'no wake into the pause menu'
            time.sleep(2)
            log=text()
        self.check_boot()
        self.r.run('echo 0 >/sys/class/rtc/rtc0/wakealarm')
        backlight=self.night_wake(i) if night else None
        if night:
            self.night_health(i,'wake')
        # What woke the kernel: its last wake interrupt and that line of /proc/interrupts (the RTC, or the power chip's NMI
        # that carries the power key). The wakeup-source counters stay 0 for the power chip on this kernel.
        irq=self.r.text('cat /sys/power/pm_wakeup_irq',check=False).strip()
        line=next((l for l in self.r.text('cat /proc/interrupts').splitlines() if l.split(':')[0].strip()==irq),'')
        woke={'irq':irq,'line':' '.join(line.split()[5:]) if line else ''}
        assert 'state saved for' in log,'no confirmed save before the suspend'
        assert 'awake (still paused)' in log,'the game ran on after the wake'
        frame=self.record()
        assert 'Continue' in frame.text(),'no pause menu after the wake'
        self.shot(f'cycle-{i}-paused-after-wake')
        row={'cycle':i,'woke_by':woke,'helper':re.findall(r'brick-suspend: [^\n]*',log),
             'screen_on_ms':None,'radios':self.read('radios.log').strip()}
        if night:
            row['backlight']=backlight
            assert 'rtc' in woke['line'], f'not woken by RTC: {woke}'
        m=re.search(r'wake.*?screen on (\d+) ms',log)
        if m: row['screen_on_ms']=int(m.group(1))
        if self.a.physical:
            assert 'axp' in woke['line'] or 'nmi' in woke['line'],f'not woken by the power key (PMIC): {woke}'
        mark=len(self.log())
        self.cmd('a')  # Continue: the menu opens on it
        self.until(lambda: 'play resumed' in self.log()[mark:],10)
        if night:
            # Brick screen-off intentionally pauses the core. The counter delta
            # covers suspend/resume and Continue; the observation wait is dark.
            self.night_dark()
        time.sleep(8)
        sample=self.audio_sample()
        row['delta']={k:v-self.last[k] for k,v in self.counters(sample).items()}
        self.last=self.counters(sample)
        dm=self.kernel_since()
        row['kernel']={'sdio_rto':dm.count('RTO'),'wifi_reinit':dm.count('xradio_core_reinit end'),
                       'suspended_s':re.findall(r'Suspended for ([0-9.]+) seconds',dm)}
        row['route']=bool(re.search(r'^wlan0\s+00000000',self.r.text('cat /proc/net/route'),re.M))
        if night:
            measurements=self.out/f'cycle-{i}-measurements.json'
            measurements.write_text(json.dumps(row,indent=2)+'\n')
            try:
                self.until(lambda: bool(re.search(r'^wlan0\s+00000000',self.r.text('cat /proc/net/route'),re.M)),20)
            except TimeoutError as e:
                raise AssertionError('WLAN default route did not return after wake') from e
            row['route']=True
            after_health=self.night_health(i,'after')
            for key in ('known_wifi_warn','known_wifi_sdio'):
                after_health[key]-=before_health[key]
            row.update(after_health)
            # Save the failed measurements as well as successful cycles.
            measurements.write_text(json.dumps(row,indent=2)+'\n')
            assert not any(row['delta'].values()), 'sound errors during night cycle: '+json.dumps(row['delta'])
        if self.a.bt:
            n=0
            while 'Powered: yes' not in self.r.text('bluetoothctl show',check=False) and n<20:
                time.sleep(1); n+=1
            row['bt_powered_after_s']=n
            self.r.run('(bluetoothctl --timeout 4 scan on >/dev/null 2>&1 &); sleep 2',check=False)
            row['bt_discovering']='Discovering: yes' in self.r.text('bluetoothctl show',check=False)
        self.cycles.append(row)
        (self.out/'cycles.json').write_text(json.dumps(self.cycles,indent=2)+'\n')
        return json.dumps(row)

    def sleep(self):
        self.step('01-shelf',lambda: 'scratch Game Boy cartridge on shelf')
        if not self.step('02-game',self.launch_game):
            return
        if getattr(self.a,'night_soak',False):
            self.night_dark()
        self.kernel_mark=0.0
        self.kernel_since()
        time.sleep(5)
        self.cycles=[]
        self.last=self.counters(self.audio_sample())
        self.metrics['audio_before_cycles']=dict(self.last)
        for i in range(1,self.a.cycles+1):
            if not self.step(f'{10+i}-sleep-wake',lambda i=i: self.sleep_cycle(i)):
                return
        def clean():
            bad=[(c['cycle'],c['delta']) for c in self.cycles if any(c['delta'].values())]
            assert not bad,f'sound errors at the transition: {bad}'
            return f'{len(self.cycles)} cycles: 0 xruns, write errors, recoveries, underruns, dropped frames'
        self.step('30-sound-clean',clean)

    def select_trace(self, predicate, limit=60):
        # List looks clamp at their ends. After returning from a console the
        # cursor stays on that system, below Continue, so Down alone cannot find it.
        for direction in ('down','up'):
            seen=set()
            for _ in range(limit):
                frame=next((e for e in reversed(self.trace()) if e['event']=='frame' and e['pid']==self.ui),None)
                if frame and predicate(frame.get('sel','')):
                    return frame
                where=(frame.get('screen'),frame.get('sel')) if frame else None
                if where in seen:break
                seen.add(where)
                self.press(direction)
        raise AssertionError('requested shelf entry not reachable')

    def settings_press(self,key):
        # Page transitions can finish after the nominal key gap. Read the probe
        # only after the frame that acknowledges this exact input was presented.
        self.timed_press(key,('settings','setup','manual'),'last_settings_navigation_ms')
        if key=='a' and self.record().title()=='Wi-Fi':
            # Initial scan results replace the provisional tail rows and cursor.
            # Let that bounded worker settle before collecting reachability.
            time.sleep(1)
        return self.record()

    def settings(self):
        self.timed_press('start',('settings',),'settings_open_ms')
        visited=[]
        def walk(path, depth=0):
            f=self.record()
            info_only=(dict(f.hints).get('B')=='Back' and 'A' not in dict(f.hints))
            if depth>=2 and (info_only or f.title() in ('Test buttons','Battery','The basics in 7 cards','Welcome')) and not f.focused() and not f.controls():
                # Informational/empty pages and the first Tour card have no rows. Their parent
                # still verifies the FIFO B returns to its original row; this
                # does not claim a physical controller test. Other pages without
                # focus fail, including layouts with missing navigation marks.
                shot=self.shot('settings-'+str(len(visited)+1))
                visited.append({'path':path,'rows':[],'status':'PASS','jpeg':shot})
                return
            reached=set()
            drawn=set()
            # Only this known system grid uses horizontal keys for focus. On
            # service/editor pages Left/Right could change a real setting.
            directions=('down','up','right','left') if f.title()=='Add your games' else ('down','up')
            for direction in directions:
                seen=set()
                for _ in range(60):
                    f=self.record()
                    controls=f.controls()
                    drawn.update(c['name'] for c in controls)
                    focused=f.focused()
                    assert focused, f'no D-pad focus at {path}'
                    # A network scan can insert a row above the cursor while
                    # Down keeps the same label selected. Only a repeated
                    # focus AND visible row set establish the end of a walk.
                    state=(focused,tuple(c['name'] for c in controls))
                    if state in seen:
                        break
                    seen.add(state)
                    fresh=focused not in reached
                    reached.add(focused)
                    if fresh and depth<2 and may_open(f,focused):
                        before=f.sig()
                        self.settings_press('a')
                        child=self.record()
                        if child.sig()!=before:
                            walk(path+'/'+focused,depth+1)
                            self.settings_press('b')
                            back=self.record()
                            assert back.focused()==focused and back.title()==f.title(), f'B did not restore {path}/{focused}'
                    self.timed_press(direction,('settings','setup','manual'),'last_settings_navigation_ms')
            assert not drawn-reached, f'unreachable rows at {path}: {sorted(drawn-reached)}'
            shot=self.shot('settings-'+str(len(visited)+1))
            visited.append({'path':path,'rows':sorted(reached),'status':'PASS','jpeg':shot})
        self.step('01-settings-walk',lambda: (walk('Settings'),visited)[1])
        (self.out/'settings-walk.json').write_text(json.dumps(visited,indent=2)+'\n')

    def perf_idle(self):
        self.perf()
        self.timed_press('b',latency.SHELF,'details_close_ms')
        frame=next(e for e in reversed(self.trace()) if e['event']=='frame' and e['pid']==self.ui)
        if not is_idle_shelf(frame,self.theme):
            self.timed_press('b',('shelf',),'home_for_idle_ms')
        self.idle()

    def idle(self):
        helper=Path(__file__).resolve().parents[1]/'baseline-device.sh'
        self.r.put(self.work+'/baseline.sh',helper.read_bytes())
        def on_shelf():
            frame=next(e for e in reversed(self.trace()) if e['event']=='frame' and e['pid']==self.ui)
            assert is_idle_shelf(frame,self.theme),'idle must measure the real shelf, not Details or a list submenu'
            self.metrics['idle_shelf']={'look':self.theme,'screen':frame['screen'],'selection':frame.get('sel')}
            return 'visible shelf, screen on at 3/255, sound off, no game'
        assert self.step('01-idle-shelf',on_shelf),'not on Home for idle measurement'
        time.sleep(15)  # Let startup workers settle before measuring steady idle.
        self.metrics['idle_temperature_before_mC']=self.temperatures()
        hz=clock_ticks(self.r.run('cat /proc/'+str(self.ui)+'/auxv'))
        trace=self.idle_trace_start()
        before=self.r.text('cat /proc/'+str(self.ui)+'/stat; cat /proc/uptime').splitlines()
        command='BASELINE_PID='+str(self.ui)+' TICKS='+str(hz)+' UILOG='+self.work+'/ui.log DATA_DIRS='+self.work+'/data BL='+HW+'/sys/class/backlight/panel/brightness sh '+self.work+'/baseline.sh idle '+str(self.a.idle_seconds)+' '+Q(self.a.label)
        raw=self.r.text(command,timeout=self.a.idle_seconds+20)
        after=self.r.text('cat /proc/'+str(self.ui)+'/stat; cat /proc/uptime').splitlines()
        self.metrics['idle_temperature_after_mC']=self.temperatures()
        seconds=float(after[1].split()[0])-float(before[1].split()[0])
        self.metrics['idle_cpu_pct']=(process_ticks(after[0])-process_ticks(before[0]))/hz/seconds*100
        self.metrics['idle_cpu_seconds']=seconds
        self.metrics['clock_ticks_per_s']=hz
        if trace:
            self.r.run('echo 0 >'+trace+'/tracing_on')
            wakeups=self.r.text('cat '+trace+'/trace')
            (self.out/'idle-wakeups.trace').write_text(wakeups)
            lost=re.search(r'entries-in-buffer/entries-written:\s*(\d+)/(\d+)',wakeups)
            assert not lost or lost[1]==lost[2],'wakeup trace overflowed'
            count=sum('sched_wakeup:' in line for line in wakeups.splitlines() if not line.startswith('#'))
            self.metrics['idle_wakeups_per_s']=count/seconds
            self.metrics['idle_wakeup_count']=count
        (self.out/'idle.txt').write_text(raw)
        self.metrics['idle']={k:v for line in raw.splitlines() if '=' in line for k,v in [line.split('=',1)]}
        assert self.metrics['idle']['pid']==str(self.ui),'idle helper measured the wrong UI process'
        assert self.metrics['idle']['window_state']=='awake-whole-window','idle sample crossed screen-off'
        assert self.metrics['idle']['backlight']=='3','idle screen was not at the requested level'
        status=self.metrics['idle'].get('battery_status')
        self.metrics['battery_discharge_pct_per_h']=(float(self.metrics['idle']['battery_pct_per_h'])
            if status=='Discharging' and self.metrics['idle'].get('battery_pct_per_h') not in (None,'n/a') else None)
        if status!='Discharging':
            self.metrics['battery_unmeasured_reason']='battery is '+str(status)+'; a charging percentage is not an idle discharge rate'
        self.step('02-idle-sample',lambda:self.metrics['idle'])

    def temperatures(self):
        raw=self.r.text('for d in /sys/class/thermal/thermal_zone*; do [ -r "$d/temp" ] || continue; printf "%s\\t%s\\t%s\\n" "${d##*/}" "$(cat "$d/type")" "$(cat "$d/temp")"; done')
        return [{'zone':zone,'type':kind,'mC':int(value)} for line in raw.splitlines()
                for zone,kind,value in [line.split('\t')]]

    def idle_trace_start(self):
        # A private trace instance preserves every pre-existing global trace and
        # buffer. Mount debugfs only below our own scratch directory if needed.
        command='''set -e
W='''+Q(self.work)+'''
T=/sys/kernel/debug/tracing
if [ ! -d "$T/instances" ]; then
 mkdir "$W/debug"
 mount -t debugfs none "$W/debug" || exit 1
 touch "$W/debugfs-mounted"
 T="$W/debug/tracing"
fi
test -d "$T/instances"
T="$T/instances/brick-journey-'''+str(os.getpid())+'''"
mkdir "$T"
echo "$T" >"$W/ftrace-instance"
echo 0 >"$T/tracing_on"
echo 256 >"$T/buffer_size_kb"
filter=
for p in /proc/'''+str(self.ui)+'''/task/*; do
 [ -z "$filter" ] || filter="$filter || "
 filter="${filter}pid == ${p##*/}"
done
echo "$filter" >"$T/events/sched/sched_wakeup/filter"
echo 1 >"$T/events/sched/sched_wakeup/enable"
echo 1 >"$T/tracing_on"
echo "$T"
'''
        try:
            trace=self.r.text(command).strip().splitlines()[-1]
            self.metrics['idle_wakeup_scope']='UI threads alive at sample start; later-created threads are excluded'
            return trace
        except RuntimeError as e:
            self.metrics['idle_wakeups_per_s']=None
            self.metrics['idle_wakeups_unmeasured_reason']=str(e)
            return None

    def controls(self):
        # Replay the GPIO seam through the REAL installed slider watcher. The
        # physical switch cannot be moved over SSH; BRICK_SYS redirects only its
        # input files, while the production volume helper drives the real mixer.
        self.r.run('mkdir -p '+self.work+'/gpio/sys/class/gpio/gpio243; echo 0 >'+self.work+'/gpio/sys/class/gpio/gpio243/value')
        self.press('home')
        prefix='BRICK_STATE='+self.work+'/data BRICK_AMIXER='+self.work+'/silent-amixer '
        volume=prefix+HW+'/usr/bin/volume '
        self.r.run(volume+'20')
        watcher=prefix+'BRICK_SYS='+self.work+'/gpio BRICK_SLIDER_CMD='+Q('env '+prefix+HW+'/usr/bin/volume')+' '+APP+'/bin/brick-hw slider-watch'
        self.r.background('env '+watcher,self.work+'/slider.log',self.work+'/slider.pid')
        try:
            def pin(value):
                self.r.run('echo '+str(value)+' >'+self.work+'/gpio/sys/class/gpio/gpio243/value')
            def mute():
                pin(1)
                self.until(lambda:self.r.text('test -e '+self.work+'/data/brick-muted && echo muted',check=False).strip()=='muted')
                before=self.read('data/brick-volume-curve3')
                self.press('volup')
                time.sleep(.3)
                assert self.read('data/brick-volume-curve3')==before,'keys changed remembered volume while muted'
                return 'real slider watcher/helper: mute holds remembered level; GPIO input replay'
            self.step('01-slider-mute',mute)
            def unmute():
                pin(0)
                self.until(lambda:self.r.text('test ! -e '+self.work+'/data/brick-muted && echo unmuted',check=False).strip()=='unmuted')
                assert self.read('data/brick-volume-curve3').strip()=='20'
                return 'remembered 20% restored; physical output remains inaudible'
            self.step('02-slider-unmute',unmute)
            def steps():
                values=[]
                for key,pct in (('volup',25),('volup',30),('voldown',25),('voldown',20),('voldown',15),('voldown',10),('voldown',5)):
                    self.press(key)
                    self.until(lambda:self.read('data/brick-volume-curve3').strip()==str(pct),3)
                    saved=self.read('data/brick-volume-curve3').strip()
                    assert saved==str(pct),(pct,saved)
                    raw=self.r.text("amixer -c 0 cget 'name=digital volume' | sed -n 's/^ *: values=//p'").strip()
                    values.append({'percent':pct,'codec_raw':raw})
                self.metrics['volume_steps']=values
                return verify_volume_steps(values)
            self.step('03-volume-steps',steps)
        finally:
            self.r.run('p=$(cat '+self.work+'/slider.pid); if tr "\\000" " " </proc/$p/cmdline | grep -q "brick-hw slider-watch"; then kill "$p"; fi; true')

    def network(self):
        if not self.a.wifi_cycle:
            # A real run reset the firmware kernel. A release run must stay red
            # rather than repeat that hazardous experiment without an opt-in.
            self.results.append({'step':'01-wifi-off-on','status':'BLOCKED',
                'detail':'known firmware reset during rfkill cycle; --wifi-cycle is an explicit hazardous opt-in',
                'jpeg':self.shot('01-wifi-off-on')})
            self.flush()
            print('BLOCKED 01-wifi-off-on known firmware reset; radio left unchanged',flush=True)
            self.step('02-ota-check-only',self.ota_check)
            return
        # Drop the radio briefly with an autonomous restore, rather than activating
        # arbitrary service rows. Existing network daemons keep their exact PIDs.
        script='''#!/bin/sh
W=$1
r=
for f in /sys/class/rfkill/rfkill*; do [ "$(cat "$f/type")" != wlan ] || r=$f; done
[ -n "$r" ] || exit 2
echo "$r" >"$W/wifi-radio"
cat "$r/soft" >"$W/wifi-soft-before"
[ "$(cat "$r/soft")" = 0 ] || exit 3
trap 'cat "$W/wifi-soft-before" >"$r/soft"' EXIT HUP INT TERM
echo 1 >"$r/soft"
sleep 4
cat "$r/soft" >"$W/wifi-off-result"
SWAYSOCK=/tmp/pocket-ui/sway.sock BRICK_FB='''+APP+'''/bin/pocket-fb '''+HW+'''/usr/bin/grim "$W/wifi-off.png"
echo 0 >"$r/soft"
for p in $(pidof udhcpc); do kill -USR1 "$p"; done
sleep 5
cat "$r/soft" >"$W/wifi-on-result"
'''
        self.r.put(self.work+'/wifi.sh',script.encode())
        before_daemons=self.r.text('pidof wpa_supplicant udhcpc',check=False).split()
        self.r.background('sh '+self.work+'/wifi.sh '+self.work,self.work+'/wifi.log',self.work+'/wifi.pid')
        def online():
            try:
                return self.read('wifi-on-result').strip()=='0'
            except (RuntimeError,subprocess.TimeoutExpired):
                return False
        def cycle():
            self.until(online,65)
            assert self.read('wifi-off-result').strip()=='1'
            routes=self.r.text('cat /proc/net/route').splitlines()[1:]
            assert any(line.split()[1]=='00000000' for line in routes),'default route did not return'
            assert sorted(self.r.text('pidof wpa_supplicant udhcpc',check=False).split())==sorted(before_daemons),'network daemon identity changed'
            raw=self.r.run('cat '+self.work+'/wifi-off.png')
            subprocess.run(['convert','-','-resize','768x','-quality','82',str(self.out/'wifi-off.jpg')],input=raw,check=True,timeout=8,capture_output=True)
            return 'radio soft-block 1 then 0; route returned; existing daemons retained'
        if not self.step('01-wifi-off-on',cycle):
            return  # No later input when the radio cycle may have reset the UI.
        self.step('02-ota-check-only',self.ota_check)

    def ota_check(self):
        self.press('start')
        self.focus('^System')
        self.press('a')
        self.focus('^Updates')
        self.press('a')
        self.until(lambda: any(text in self.record().text() for text in ('up to date','newest','available','published','Couldn’t',"Couldn't",'Could not','could not','No updates')),30)
        text=self.record().text()
        assert not any(x in text for x in ('Couldn’t',"Couldn't",'Could not','could not')),text
        assert 'up to date' in text or 'available' in text,'update check returned no usable manifest: '+text
        return {'channel':'https://pocketui.xyz/updates/brick/update.json','display':text,'installed':False}

    def check_boot(self):
        expected=getattr(self,'boot_id',None)
        if expected and self.r.text('cat /proc/sys/kernel/random/boot_id').strip()!=expected:
            # RAM backups/guards disappear on reboot. Preserve read-only evidence
            # on the host and leave recovery to the saved config-before.tar.
            for name,command in [('reset-dmesg.txt','dmesg'),('reset-pstore.tar','tar -cf - -C /sys/fs/pstore .'),
                                 ('reset-pstore-md5.txt','md5sum /sys/fs/pstore/*')]:
                (self.out/name).write_bytes(self.r.run(command,check=False))
            raise RuntimeError('device rebooted; RAM restore unavailable; recover from host config-before.tar; no further device writes')

    def crash_check(self):
        self.check_boot()
        now=self.r.text('dmesg')
        before=self.read('kernel-before')
        delta=kernel_delta(before,now)
        if getattr(self.a,'night_soak',False):
            self.metrics['night_kernel']=night_kernel_health(delta)
        else:
            assert not re.search(r'Kernel panic|Oops:|BUG:|mmc.*(?:error|CRC)|sunxi-mmc.*error',delta,re.I),delta[-1000:]
        assert not fatal_log_lines(self.log()),'application crash in session log: '+str(fatal_log_lines(self.log()))
        assert self.r.text('md5sum /sys/fs/pstore/*')==self.read('pstore-before'),'pstore changed'
        return 'no new app panic, kernel Oops/MMC error or pstore change'


def main():
    p=argparse.ArgumentParser(description=__doc__)
    host_file=Path.home()/'.config/pocket-ui/brick-host'
    p.add_argument('--host', default=os.environ.get('DC_HOST') or (host_file.read_text().strip() if host_file.exists() else None))
    p.add_argument('--rom',type=Path,default=Path.home()/'.config/pocket-ui/brick-smoke.gb')
    p.add_argument('--binary',type=Path)
    p.add_argument('--key-probe',type=Path,help='ARM build of examples/brick_keys.rs, for the lights/keys session')
    p.add_argument('--core',type=Path)
    p.add_argument('--owner-watch-binary', type=Path, help='ARM build of scripts/brick/owner-watch.c; required for sleep sessions')
    p.add_argument('--out',type=Path,required=True)
    p.add_argument('--label',required=True)
    p.add_argument('--expect-version',help='refuse before mutation if the installed release differs')
    p.add_argument('--phase',choices=['all','first-start','perf','perf-idle','game','settings','network','controls','idle','sleep','lights','routes'],default='all')
    p.add_argument('--routes',type=Path,default=Path(__file__).resolve().parents[1]/'release-routes.json',help='routes: the expected table')
    p.add_argument('--family',default='TrimUI Brick',help='routes: the family of the table')
    p.add_argument('--systems',help='routes: only these systems (comma separated); a session holds about 20 starts')
    p.add_argument('--route-seconds',type=int,default=10,help='routes: how long each game runs before quit without saving')
    p.add_argument('--cycles',type=int,default=5,help='sleep: suspend/resume cycles mid-game')
    p.add_argument('--alarm-seconds',type=int,default=20,help='sleep: the RTC safety alarm (tests only)')
    p.add_argument('--physical',action='store_true',help='sleep: a person presses the power button to sleep and wake')
    p.add_argument('--night-soak',action='store_true',help='sleep: bounded silent/dark RTC batch with per-cycle LCD, route, battery, audio and crash checks')
    p.add_argument('--bt',action='store_true',help='sleep: Bluetooth on (scratch pairings) for the session')
    p.add_argument('--wifi-cycle',action='store_true',help='hazardous opt-in: a real rfkill cycle reset the Brick kernel; default stays BLOCKED')
    p.add_argument('--cold',action='store_true',help='drop file caches before process start; not a firmware cold boot')
    p.add_argument('--hold-seconds',type=float,default=10)
    p.add_argument('--idle-seconds',type=int,default=60)
    a=p.parse_args()
    try:
        validate_night_args(a)
    except ValueError as e:
        p.error(str(e))
    for flag,path in (('--rom',a.rom),('--binary',a.binary),('--core',a.core),('--owner-watch-binary',a.owner_watch_binary)):
        if path is not None and not path.is_file():
            p.error(f'{flag}: file does not exist: {path}')
    if not a.host:
        p.error('set --host, DC_HOST, or ~/.config/pocket-ui/brick-host')
    if not 5<=a.idle_seconds<=360 or not 1<=a.hold_seconds<=30:
        p.error('idle must be 5..360 seconds, D-pad hold 1..30 seconds')
    if a.phase=='all':
        # The controller owns no lock. Each bounded child takes it independently,
        # allowing the other device users between phases of a release check.
        a.out.mkdir(parents=True,exist_ok=False)
        rows=[]
        for phase in ('first-start','perf','game','controls','settings','network','idle'):
            command=[sys.executable,__file__,'--host',a.host,'--rom',str(a.rom),
                     '--out',str(a.out/phase),'--label',a.label,'--phase',phase,
                     '--idle-seconds',str(a.idle_seconds),'--hold-seconds',str(a.hold_seconds)]
            for flag,value in (('--binary',a.binary),('--core',a.core),('--expect-version',a.expect_version)):
                if value: command.extend([flag,str(value)])
            if a.cold: command.append('--cold')
            if a.wifi_cycle: command.append('--wifi-cycle')
            result=subprocess.run(command,timeout=1500)
            rows.append({'phase':phase,'exit':result.returncode})
            (a.out/'summary.json').write_text(json.dumps(rows,indent=2)+'\n')
            report=a.out/phase/'result.json'
            if not report.exists() or any(step['status']=='BLOCKED' or (step['step']=='restore' and step['status']=='FAIL')
                    for step in json.loads(report.read_text())['steps']):
                break  # An uncertain restoration blocks every later device phase.
        return int(any(row['exit'] for row in rows))
    if os.environ.get('BRICK_JOURNEY_FLOCK')!='1':
        # Use the same visible utility invocation as the other Brick harnesses.
        # Python's flock is also regression-tested against it, but this removes
        # ambiguity when operators inspect the process tree during a session.
        os.execvpe('flock',['flock','-n','/tmp/brick-device.lock','env',
                   'BRICK_JOURNEY_FLOCK=1',sys.executable,__file__,*sys.argv[1:]],os.environ)
    def interrupt(signum, frame):
        raise TimeoutError('session interrupted; restoring the device')
    signal.signal(signal.SIGTERM,interrupt)
    signal.signal(signal.SIGALRM,interrupt)
    signal.signal(signal.SIGUSR2,interrupt)
    with open('/tmp/brick-device.lock','w') as lock:
        r=Remote(a.host)
        journey=Journey(a,r)
        signal.alarm(530)
        try:
            journey.prepare()
            getattr(journey,a.phase.replace('-','_'))()
            journey.step('99-crash-free',journey.crash_check)
        except Exception as e:
            status='BLOCKED' if isinstance(e,DeviceBusy) else 'FAIL'
            journey.results.append({'step':a.phase+'-run','status':status,'detail':str(e)})
            print(status,a.phase,str(e),flush=True)
        finally:
            try:
                journey.cleanup()
            except Exception as e:
                journey.results.append({'step':'restore','status':'FAIL','detail':str(e)})
                raise
            finally:
                journey.flush()
                r.close()
                signal.alarm(0)
        return int(any(s['status']!='PASS' for s in journey.results))


if __name__=='__main__':
    sys.exit(main())
