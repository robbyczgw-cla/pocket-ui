#!/usr/bin/env python3
"""Host-only TrimUI Smart Pro S (TG5050 / Allwinner A523 / Mali-G57) regression and safety tests.
Exercises real deploy/brick scripts and brick-hw.c against synthetic sysfs/hwroot trees; no hardware required.
"""
import os
from pathlib import Path
import re
import shutil
import stat
import struct
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parent.parent
START_SH = ROOT / 'deploy/brick/start.sh'
HELPERS = ROOT / 'deploy/brick/hwroot/usr/bin'
PORTMASTER_ENV = ROOT / 'deploy/brick/portmaster/device-env.sh'
BRICK_HW_C = ROOT / 'deploy/brick/brick-hw.c'

A133P_GPIOS = ('107', '227', '110', '114', '243')
EV_SYN, EV_SW, SW_HEADPHONE_INSERT = 0, 5, 2


def start_block(start_marker, end_marker):
    text = START_SH.read_text()
    start = text.index(start_marker)
    return text[start:text.index(end_marker, start)]


def mk_exec(path, body):
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text('#!/bin/sh\n' + body + '\n')
    path.chmod(0o755)
    return str(path)


def wait_gone(path, seconds=8):
    deadline = time.monotonic() + seconds
    while Path(path).exists() and time.monotonic() < deadline:
        time.sleep(0.02)
    return not Path(path).exists()


def host_cc():
    return shutil.which('cc') or shutil.which('gcc')


# EVIOCGSW cannot be asked of a FIFO or a plain file, and creating a real evdev needs /dev/uinput. This preload answers
# EVIOCGSW from FAKE_SW (bit SW_HEADPHONE_INSERT) and passes every other ioctl to the C library.
FAKE_EVDEV_C = r"""
#define _GNU_SOURCE
#include <dlfcn.h>
#include <linux/input.h>
#include <stdarg.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
int ioctl(int fd, unsigned long req, ...) {
  va_list ap; va_start(ap, req); void *arg = va_arg(ap, void *); va_end(ap);
  if ((req & ~((unsigned long)_IOC_SIZEMASK << _IOC_SIZESHIFT)) == (EVIOCGSW(0) & ~((unsigned long)_IOC_SIZEMASK << _IOC_SIZESHIFT))) {
    const char *v = getenv("FAKE_SW");
    if (!v) return -1;
    size_t len = _IOC_SIZE(req);
    memset(arg, 0, len);
    if (*v == '1') ((unsigned char *)arg)[SW_HEADPHONE_INSERT / 8] |= 1 << (SW_HEADPHONE_INSERT % 8);
    return 0;
  }
  int (*real)(int, unsigned long, ...) = (int (*)(int, unsigned long, ...))dlsym(RTLD_NEXT, "ioctl");
  return real(fd, req, arg);
}
"""


def shells():
    found = []
    if shutil.which('dash'):
        found.append(['dash'])
    if shutil.which('busybox'):
        found.append(['busybox', 'ash'])
    return found or [['sh']]


class SmartProS(unittest.TestCase):
    def make_boot_files(self, root):
        (root / 'gpu').mkdir(exist_ok=True)
        (root / 'gpu/max_freq').write_text('888000000')
        (root / 'app/bin').mkdir(parents=True)
        (root / 'app/hwroot/usr').mkdir(parents=True)
        (root / 'app/hwroot/usr/bin').symlink_to(HELPERS, target_is_directory=True)
        mk_exec(root / 'app/bin/brick-hw', 'test "$1" = limit || exit 1; shift 2; exec "$@"')

    def test_identity_detection_precedes_brickpro_and_smartpro(self):
        text = START_SH.read_text()
        start = text.index('board() {')
        functions = text[start:text.index('\nBOARD=', start)]
        for shell in shells():
            for model, dt, cpuinfo, main, i2c, fb, want in [
                ('TG5050', '', '', '', False, '1280,2880', 'smartpros'),
                ('', 'allwinner,a523\0arm,sun55iw3p1\0', '', '', True, '1024,16384', 'smartpros'),
                ('', '', 'Hardware\t: sun55iw3\n', '', True, '1280,2880', 'smartpros'),
                ('', '', '', 'xx Trimui Smart Pro S xx', False, '1280,2880', 'smartpros'),
                ('TG4040', 'allwinner,sun50iw10p1', '', 'Trimui Brick Pro', True, '1024,16384', 'brickpro'),
                ('TG5040', 'allwinner,sun50iw10p1', '', 'Trimui Smart Pro', False, '1280,2880', 'smartpro'),
                ('TG3040', 'allwinner,sun50iw10p1', '', 'Trimui Brick', False, '1024,16384', 'brick'),
            ]:
                with self.subTest(shell=shell, model=model, dt=dt, cpuinfo=cpuinfo, main=main, i2c=i2c), tempfile.TemporaryDirectory() as d:
                    root = Path(d)
                    (root / 'bin').mkdir()
                    for name, content in [
                        ('virtual_size', fb),
                        ('model', model),
                        ('compatible', dt),
                        ('cpuinfo', cpuinfo),
                        ('bin/MainUI', main),
                    ]:
                        (root / name).write_text(content)
                    if i2c:
                        (root / 'i2c-3').touch()
                    env = dict(
                        os.environ,
                        FBSYS=d,
                        FW=d,
                        BRICK_MODEL_FILE=str(root / 'model'),
                        BRICK_DT=d,
                        BRICK_CPUINFO=str(root / 'cpuinfo'),
                        BRICK_I2C3=str(root / 'i2c-3'),
                    )
                    out = subprocess.check_output(shell + ['-c', functions + '\nboard'], env=env, text=True)
                    self.assertEqual(out.strip(), want)

    def test_start_hw_setup_never_touches_a133p_gpios_and_applies_tg5050_guards(self):
        text = START_SH.read_text()
        # Extract DRM/mali block and Step 3 hardware block.
        mali_start = text.index('MALI_LIB=')
        mali_block = text[mali_start:text.index('# The Smart Pro\'s display', mali_start)]
        hw_start = text.index('GPIO_SYS=${BRICK_GPIO_SYS')
        hw_block = text[hw_start:text.index('# The kernel prints', hw_start)]
        la_start = text.index('LA=${BRICK_LED_ANIM')
        la_block = text[la_start:text.index('# --- 4.', la_start)]

        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                self.make_boot_files(root)
                gpio = root / 'gpio'
                gpio.mkdir()
                export_log = root / 'export.log'
                # Export file records all writes by appending? Plain sh uses '>', so we inspect final file AND
                # pre-create sentinel A133P gpio directories with immutable marker contents.
                (gpio / 'export').write_text('UNTOUCHED\n')
                for pin in A133P_GPIOS:
                    pdir = gpio / f'gpio{pin}'
                    pdir.mkdir()
                    (pdir / 'direction').write_text('SENTINEL_DIR\n')
                    (pdir / 'value').write_text('SENTINEL_VAL\n')
                # Pre-create TG5050 motor gpio236 + /sys/class/motor/level.
                (gpio / 'gpio236').mkdir()
                (gpio / 'gpio236/direction').write_text('in\n')
                (gpio / 'gpio236/value').write_text('1\n')
                motor = root / 'motor'
                motor.mkdir()
                (motor / 'level').write_text('30000\n')

                # DRM DSI rotation files.
                drm = root / 'drm-dsi'
                drm.mkdir()
                (drm / 'rotate').write_text('0\n')
                (drm / 'force_rotate').write_text('0\n')

                # Mali library without libEGL.so.1 / libGLESv2.so.2 / libgbm.so.1.
                usr_lib = root / 'usr-lib'
                usr_lib.mkdir()
                (usr_lib / 'libmali.so').write_text('fake-mali')

                # Speaker amplifier on (0) before boot; pwm_fan caps cur_state at 20; cooling_device0 has no max_state file.
                speaker = root / 'speaker-mute'
                speaker.write_text('0\n')
                fan_hwmon = root / 'pwm_fan-hwmon'
                (fan_hwmon / 'hwmon3').mkdir(parents=True)
                (fan_hwmon / 'hwmon3/user_max_state').write_text('20\n')
                cooling = root / 'cooling_device0'
                cooling.mkdir()

                # GPU devfreq capped from 888 MHz down to safe 600 MHz.
                gpu = root / '1800000.gpu'
                gpu.mkdir()
                (gpu / 'max_freq').write_text('888000000\n')

                # Fake zram sysfs + fake mkswap/swapon.
                zram = root / 'zram0'
                zram.mkdir()
                (zram / 'comp_algorithm').write_text('[lzo] lz4 zstd\n')
                (zram / 'disksize').write_text('0\n')
                swaps = root / 'swaps'
                swaps.write_text('Filename\tType\tSize\tUsed\tPriority\n')
                zram_calls = root / 'zram.calls'
                fake_mkswap = root / 'mkswap'
                fake_mkswap.write_text(f'#!/bin/sh\necho "mkswap $*" >>"{zram_calls}"\n')
                fake_mkswap.chmod(0o755)
                fake_swapon = root / 'swapon'
                fake_swapon.write_text(f'#!/bin/sh\necho "swapon $*" >>"{zram_calls}"\n')
                fake_swapon.chmod(0o755)

                # LEDs on TG5050: effect_<z> must stay untouched (no effect=0 freeze quirk).
                led = root / 'led_anim'
                led.mkdir()
                for f, v in [
                    ('enable', '1'),
                    ('effect_enable', '1'),
                    ('max_scale', '40'),
                    ('effect_l', '4'),
                    ('effect_r', '4'),
                    ('effect_m', '4'),
                    ('effect_rgb_hex_l', '3c0000'),
                    ('effect_rgb_hex_r', '003c00'),
                    ('effect_rgb_hex_m', '00003c'),
                ]:
                    (led / f).write_text(v + '\n')

                run_dir = root / 'run'
                run_dir.mkdir()
                script = (
                    'say() { echo "$*" >>"$LOG"; }\n'
                    'BOARD=smartpros\n'
                    f'RUN={run_dir}\n'
                    f'P={root}/app\n'
                    f'FW={root}/fw\n'
                    f'LOG={root}/boot.log\n'
                    + mali_block
                    + '\n'
                    + hw_block
                    + '\n'
                    + la_block
                    + '\ntrue\n'
                )
                env = dict(
                    os.environ,
                    BRICK_GPIO_SYS=str(gpio),
                    BRICK_MOTOR_SYS=str(motor),
                    BRICK_DRM_DSI=str(drm),
                    BRICK_USR_LIB=str(usr_lib),
                    BRICK_GPU_DEVFREQ=str(gpu),
                    BRICK_ZRAM_SYS=str(zram),
                    BRICK_ZRAM_DEV='/dev/zram0',
                    BRICK_SWAPS=str(swaps),
                    BRICK_MKSWAP=str(fake_mkswap),
                    BRICK_SWAPON=str(fake_swapon),
                    BRICK_LED_ANIM=str(led),
                    BRICK_SPEAKER=str(speaker),
                    BRICK_PWM_FAN_HWMON=str(fan_hwmon),
                    BRICK_COOLING=str(cooling),
                )
                bad = dict(env, BRICK_GPU_DEVFREQ=str(root / 'missing'))
                early = script.split(hw_block)[0] + 'echo unsafe >"$RUN/started"'
                self.assertNotEqual(subprocess.run(shell + ['-c', early], env=bad).returncode, 0)
                self.assertFalse((run_dir / 'started').exists())
                subprocess.run(shell + ['-c', script], env=env, check=True, timeout=10)

                # HARD SAFETY GUARD: ZERO A133P GPIOs (107, 227, 110, 114, 243) may ever be written!
                self.assertEqual((gpio / 'export').read_text().strip(), 'UNTOUCHED', 'export must not be written for A133P pins')
                for pin in A133P_GPIOS:
                    self.assertEqual((gpio / f'gpio{pin}/direction').read_text().strip(), 'SENTINEL_DIR', f'A133P gpio{pin} direction written on TG5050!')
                    self.assertEqual((gpio / f'gpio{pin}/value').read_text().strip(), 'SENTINEL_VAL', f'A133P gpio{pin} value written on TG5050!')

                # TG5050 motor off on gpio236 + /sys/class/motor/level.
                self.assertEqual((gpio / 'gpio236/direction').read_text().strip(), 'out')
                self.assertEqual((gpio / 'gpio236/value').read_text().strip(), '0')
                self.assertEqual((motor / 'level').read_text().strip(), '0')

                # DRM rotation applied.
                self.assertEqual((drm / 'rotate').read_text().strip(), '1')
                self.assertEqual((drm / 'force_rotate').read_text().strip(), '1')

                # Mali SONAME symlinks created in $RUN/lib.
                self.assertTrue((run_dir / 'lib/libEGL.so.1').is_symlink())
                self.assertTrue((run_dir / 'lib/libGLESv2.so.2').is_symlink())
                self.assertEqual(os.readlink(run_dir / 'lib/libEGL.so.1'), str(usr_lib / 'libmali.so'))
                self.assertEqual(os.readlink(run_dir / 'lib/libGLESv2.so.2'), str(usr_lib / 'libmali.so'))
                self.assertEqual(os.readlink(run_dir / 'lib/libgbm.so.1'), str(usr_lib / 'libmali.so'))

                # Speaker amplifier off until the volume restore; the fan's user cap released to the full range (31).
                self.assertEqual(speaker.read_text().strip(), '1')
                self.assertEqual((fan_hwmon / 'hwmon3/user_max_state').read_text().strip(), '31')
                boot_log = (root / 'boot.log').read_text()
                self.assertIn('GPU capped at 600 MHz (1800000.gpu, verified max_freq=600000000)', boot_log)
                self.assertIn('DSI rotate=1 force_rotate=1', boot_log)
                self.assertIn('libgbm.so.1', boot_log)
                self.assertIn('fan cap', boot_log)
                self.assertIn('user_max_state=31', boot_log)

                # Safe 600 MHz GPU cap enforced.
                self.assertEqual((gpu / 'max_freq').read_text().strip(), '600000000')

                # 512 MB zram configured with zstd.
                self.assertEqual((zram / 'comp_algorithm').read_text().strip(), 'zstd')
                self.assertEqual((zram / 'disksize').read_text().strip(), '536870912')
                self.assertEqual(zram_calls.read_text().splitlines(), ['mkswap /dev/zram0', 'swapon /dev/zram0'])

                # LEDs off via 000000 + max_scale=0 + enable=0 without touching effect_<z>.
                for z in ('l', 'r', 'm'):
                    self.assertEqual((led / f'effect_rgb_hex_{z}').read_text().strip(), '000000')
                    self.assertEqual((led / f'effect_{z}').read_text().strip(), '4', f'effect_{z} must not be set to 0 on TG5050')
                self.assertEqual((led / 'max_scale').read_text().strip(), '0')
                self.assertEqual((led / 'effect_enable').read_text().strip(), '0')
                self.assertEqual((led / 'enable').read_text().strip(), '0')

    def test_backlight0_mapped_directly_without_disp_ioctl(self):
        text = START_SH.read_text()
        start = text.index('SAVED_BRIGHT=')
        block = text[start:text.index('# Power, held for 6 s', start)]
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                hw = root / 'hwroot'
                (hw / 'sys/class/backlight').mkdir(parents=True)
                bl0 = root / 'backlight0'
                bl0.mkdir()
                (bl0 / 'max_brightness').write_text('255\n')
                (bl0 / 'brightness').write_text('10\n')
                state = root / 'state'
                state.mkdir()
                (state / 'brick-brightness').write_text('80\n')
                # Sentinel brick-hw that fails if invoked for watch (/dev/disp ioctl).
                app_bin = root / 'app/bin'
                app_bin.mkdir(parents=True)
                (app_bin / 'brick-hw').write_text(f'#!/bin/sh\necho "CALLED $*" >"{root}/hw.called"\nexit 99\n')
                (app_bin / 'brick-hw').chmod(0o755)

                script = (
                    'say() { :; }\n'
                    f'BOARD=smartpros; STATE={state}; HW={hw}; P={root}/app; LOG={root}/boot.log\n'
                    + block
                    + '\nprintf "%s|%s\\n" "$BRICK_SLIDER_GPIO" "$HWPID"\n'
                )
                out = subprocess.check_output(
                    shell + ['-c', script],
                    env=dict(os.environ, BRICK_BACKLIGHT0=str(bl0)),
                    text=True,
                )
                self.assertEqual(out.strip(), '363|')
                self.assertFalse((root / 'hw.called').exists(), 'brick-hw watch (/dev/disp) must never start on TG5050')
                self.assertTrue((hw / 'sys/class/backlight/panel').is_symlink())
                self.assertEqual(os.readlink(hw / 'sys/class/backlight/panel'), str(bl0))
                self.assertEqual((bl0 / 'brightness').read_text().strip(), '204')

    def test_brick_hw_binary_reads_gpio363_and_backlight0_without_touching_a133p(self):
        cc = shutil.which('cc') or shutil.which('gcc')
        if not cc:
            self.skipTest('no host C compiler')
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            bin_path = root / 'brick-hw'
            subprocess.run([cc, '-O2', '-Wall', '-o', str(bin_path), str(BRICK_HW_C)], check=True)
            sys_root = root / 'sysroot'
            (sys_root / 'sys/class/gpio/gpio363').mkdir(parents=True)
            (sys_root / 'sys/class/gpio/gpio363/value').write_text('1\n')
            (sys_root / 'sys/class/gpio/gpio243').mkdir(parents=True)
            (sys_root / 'sys/class/gpio/gpio243/value').write_text('0\n')
            bl0 = root / 'backlight0'
            bl0.mkdir()
            (bl0 / 'brightness').write_text('120\n')

            env = dict(
                os.environ,
                POCKETUI_DEVICE='smartpros',
                BRICK_SYS=str(sys_root),
                BRICK_BACKLIGHT0=str(bl0),
                BRICK_DISP=str(root / 'nonexistent-disp'),
            )
            self.assertEqual(subprocess.check_output([str(bin_path), 'slider-get'], env=env, text=True).strip(), '1')
            limit = [str(bin_path), 'limit', '1']
            self.assertEqual(subprocess.check_output(limit + ['cat'], input=b'ramp'), b'ramp')
            self.assertEqual(subprocess.run(limit + ['sh', '-c', 'exit 9']).returncode, 9)
            stalled = subprocess.run(limit + ['sh', '-c', 'sleep 20'], capture_output=True, timeout=4)
            self.assertEqual(stalled.returncode, 124)
            gpio = sys_root / 'sys/class/gpio'
            (gpio / 'export').write_text('untouched')
            result = subprocess.run([str(bin_path), 'motor-pulse', '1'], env=env)
            self.assertEqual((gpio / 'export').read_text(), 'untouched')
            self.assertNotEqual(result.returncode, 0)
            for pin in A133P_GPIOS:
                pins = dict(env, BRICK_SLIDER_GPIO=pin)
                self.assertEqual(subprocess.check_output([str(bin_path), 'slider-get'], env=pins, text=True).strip(), '1')
            gpu = sys_root / 'sys/class/devfreq/1800000.gpu'
            gpu.mkdir(parents=True)
            stale = dict(env, POCKETUI_DEVICE='brick', BRICK_SLIDER_GPIO='243')
            self.assertEqual(subprocess.check_output([str(bin_path), 'slider-get'], env=stale, text=True).strip(), '1')
            self.assertEqual(subprocess.check_output([str(bin_path), 'bl-get'], env=env, text=True).strip(), '120')
            subprocess.run([str(bin_path), 'bl-set', '185'], env=env, check=True)
            self.assertEqual((bl0 / 'brightness').read_text().strip(), '185')

    def test_poweroff_turns_off_smartpros_leds_without_effect_zero(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                for f, v in [
                    ('enable', '1'),
                    ('effect_enable', '1'),
                    ('max_scale', '40'),
                    ('effect_l', '4'),
                    ('effect_r', '4'),
                    ('effect_m', '4'),
                    ('effect_rgb_hex_l', '3c3c3c'),
                    ('effect_rgb_hex_r', '3c3c3c'),
                    ('effect_rgb_hex_m', '3c3c3c'),
                ]:
                    (root / f).write_text(v + '\n')
                env = dict(
                    os.environ,
                    POCKETUI_DEVICE='smartpros',
                    BRICK_LED_ANIM=d,
                    BRICK_POWEROFF='/bin/true',
                    BRICK_SYNC='/bin/true',
                )
                subprocess.run(shell + [str(HELPERS / 'systemctl'), 'poweroff'], env=env, check=True, timeout=5)
                for z in ('l', 'r', 'm'):
                    self.assertEqual((root / f'effect_rgb_hex_{z}').read_text().strip(), '000000')
                    self.assertEqual((root / f'effect_{z}').read_text().strip(), '4')
                self.assertEqual((root / 'max_scale').read_text().strip(), '0')
                self.assertEqual((root / 'effect_enable').read_text().strip(), '0')
                self.assertEqual((root / 'enable').read_text().strip(), '0')

    # A fake A523 card 0: exactly the codec's control names, 'DAC Volume' 0..63. Old bare names, any DAC value above 63 and
    # any channel swap other than Off are recorded as errors. Every DAC write notes the speaker amplifier's state at that moment.
    A523_AMIXER = r'''#!/bin/sh
case " $* " in *" -s "*) while IFS= read -r line; do eval '"$0" -c 0 -q '"$line" || exit 1; done; exit ;; esac
op=; ctl=; val=
for a; do
  case "$a" in
    cget|cset) op=$a ;;
    name=*) ctl=${a#name=} ;;
    *) if [ "$op" = cset ] && [ -n "$ctl" ]; then val=$a; fi ;;
  esac
done
case "$ctl" in
  'DAC Volume') f=dac_vol ;;
  'SPK Switch') f=spk ;;
  'HPOUT Switch') f=hpout ;;
  'LINEOUTL Switch') f=lineoutl ;;
  'LINEOUTR Switch') f=lineoutr ;;
  'DACL DACR Swap') f=swap ;;
  'LINEOUT Gain') f=lineout_gain ;;
  'BT Volume') f=bt ;;
  *) echo "UNEXPECTED_CTL $ctl" >>"$FAKE_MIXER/errors"; exit 1 ;;
esac
case "$op" in
  cget) echo "  : values=$(cat "$FAKE_MIXER/$f")" ;;
  cset)
    if [ "$f" = dac_vol ] && [ "$val" -gt 63 ]; then echo "DAC Volume $val > 63" >>"$FAKE_MIXER/errors"; exit 1; fi
    if [ "$f" = swap ] && [ "$val" != Off ]; then echo "swap $val" >>"$FAKE_MIXER/errors"; fi
    if [ "$f" = dac_vol ]; then echo "dac=$val spk=$(cat "$FAKE_SPEAKER" 2>/dev/null)" >>"$FAKE_MIXER/dac-trace"; fi
    echo "$f=$val" >>"$FAKE_MIXER/trace"
    echo "$val" >"$FAKE_MIXER/$f" ;;
esac
'''

    def a523_fixture(self, d, device='smartpros'):
        root = Path(d)
        mixer = root / 'amixer'
        mixer.write_text(self.A523_AMIXER)
        mixer.chmod(0o755)
        for ctl, val in [
            ('dac_vol', '0'), ('spk', 'off'), ('hpout', 'off'), ('lineoutl', 'off'), ('lineoutr', 'off'),
            ('swap', 'On'), ('lineout_gain', '31'), ('bt', '0'),
        ]:
            (root / ctl).write_text(val + '\n')
        (root / 'speaker').write_text('1\n')
        env = dict(
            os.environ,
            POCKETUI_DEVICE=device,
            BRICK_AMIXER=str(mixer),
            BRICK_STATE=str(root / 'state'),
            BRICK_SPEAKER=str(root / 'speaker'),
            BRICK_HEADPHONES=str(root / 'headphones'),
            FAKE_MIXER=str(root),
            FAKE_SPEAKER=str(root / 'speaker'),
            BRICK_VOLUME_RAMP_DELAY='0',
            BRICK_NO_SLIDER='1',
        )
        env.pop('BRICK_HW', None)

        def vol(shell, *args):
            subprocess.run(shell + [str(HELPERS / 'volume'), *args], env=env, check=True, timeout=20)

        def val(name):
            return (root / name).read_text().strip()

        def dac_trace():
            p = root / 'dac-trace'
            lines = p.read_text().splitlines() if p.exists() else []
            p.write_text('')
            return lines

        return root, env, vol, val, dac_trace

    def test_a523_alsa_volume_controls_and_mute_restore(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, vol, val, dac_trace = self.a523_fixture(d)
                vol(shell, 'restore')
                self.assertFalse((root / 'errors').exists(), (root / 'errors').read_text() if (root / 'errors').exists() else '')
                for sw in ('spk', 'hpout', 'lineoutl', 'lineoutr'):
                    self.assertEqual(val(sw), 'on', sw)
                self.assertEqual(val('swap'), 'Off', 'the stereo channels must never be swapped')
                self.assertEqual(val('lineout_gain'), '23')
                self.assertEqual(int(val('dac_vol')), 44)  # 50% default
                # The ramp climbs in steps of 2 to 44 with the amplifier still off; it is switched on only at the end.
                trace = dac_trace()
                ramp = [int(line.split()[0][4:]) for line in trace]
                self.assertEqual(ramp[-1], 44)
                self.assertTrue(all(0 <= b - a <= 2 for a, b in zip(ramp, ramp[1:])), ramp)
                self.assertTrue(all(line.endswith('spk=1') for line in trace), trace)
                self.assertEqual(val('speaker'), '0')

                vol(shell, '80')
                self.assertEqual(int(val('dac_vol')), 55)
                self.assertEqual(val('speaker'), '0')
                dac_trace()

                vol(shell, 'mute')
                self.assertEqual(int(val('dac_vol')), 0)
                for sw in ('spk', 'hpout', 'lineoutl', 'lineoutr'):
                    self.assertEqual(val(sw), 'off', sw)
                self.assertEqual(val('speaker'), '1')
                trace = dac_trace()
                self.assertTrue(trace and all(line.endswith('spk=1') for line in trace), 'amplifier off before the DAC ramps down')

                vol(shell, 'unmute')
                self.assertEqual(int(val('dac_vol')), 55)
                self.assertEqual(val('spk'), 'on')
                self.assertEqual(val('swap'), 'Off')
                self.assertEqual(val('speaker'), '0')

                vol(shell, '100')
                self.assertEqual(int(val('dac_vol')), 63)
                vol(shell, '0')
                self.assertEqual(int(val('dac_vol')), 0)
                self.assertEqual(val('speaker'), '1')
                self.assertFalse((root / 'errors').exists(), (root / 'errors').read_text() if (root / 'errors').exists() else '')

    def test_a523_dac_curve_maps_percent_onto_0_63(self):
        for shell in shells()[:1]:
            with tempfile.TemporaryDirectory() as d:
                root, env, vol, val, _ = self.a523_fixture(d)
                vol(shell, 'restore')
                for pct, raw in [(1, 24), (5, 26), (25, 34), (50, 44), (80, 55), (99, 63), (100, 63)]:
                    with self.subTest(pct=pct):
                        vol(shell, str(pct))
                        self.assertEqual(int(val('dac_vol')), raw)
                self.assertFalse((root / 'errors').exists())

    def test_pactl_reads_the_a523_volume_back_as_the_players_percent(self):
        # pocket-ui shows the volume it reads through `pactl get-sink-volume`; on the A523 that is 'DAC Volume', never the
        # A133P's 'digital volume' (the fake card rejects that name, which used to leave the Smart Pro S without a reading).
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, vol, val, _ = self.a523_fixture(d)

                def pactl(*args):
                    return subprocess.run(shell + [str(HELPERS / 'pactl'), *args], env=env, capture_output=True, text=True, timeout=10)

                vol(shell, 'restore')
                for pct in (1, 7, 25, 50, 80, 100):
                    vol(shell, str(pct))
                    out = pactl('get-sink-volume')
                    self.assertEqual(out.returncode, 0, out.stderr)
                    self.assertIn(f'/ {pct}% /', out.stdout, (pct, out.stdout))
                self.assertIn('/ -0.00 dB', pactl('get-sink-volume').stdout, '63 is 0 dB')
                vol(shell, 'mute')
                out = pactl('get-sink-volume').stdout
                self.assertIn('/ 100% / -inf dB', out, 'mute keeps the level to come back to')
                self.assertEqual(pactl('get-sink-mute').stdout.strip(), 'Mute: yes')
                vol(shell, 'unmute')
                # A gain written by something else (no saved percent matches it) still reads as a sensible percent.
                (root / 'state/brick-volume-curve3').write_text('3\n')
                (root / 'dac_vol').write_text('44\n')
                self.assertIn('/ 51% /', pactl('get-sink-volume').stdout)
                self.assertFalse((root / 'errors').exists(), (root / 'errors').read_text() if (root / 'errors').exists() else '')

    def test_headphones_keep_the_speaker_amplifier_off_with_hpout_on(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, vol, val, _ = self.a523_fixture(d)
                (root / 'headphones').write_text('1\n')
                vol(shell, 'restore')
                self.assertEqual(int(val('dac_vol')), 44)
                self.assertEqual(val('hpout'), 'on')
                self.assertEqual(val('speaker'), '1', 'headphones in: the speaker stays off')
                vol(shell, 'mute')
                vol(shell, 'unmute')
                self.assertEqual(val('hpout'), 'on')
                self.assertEqual(val('speaker'), '1')
                # Without the watcher's file the codec's switch is asked through brick-hw jack-get.
                (root / 'headphones').unlink()
                hw = mk_exec(root / 'brick-hw', 'if [ "$1" = jack-get ]; then echo 1; exit 0; fi; exit 1')
                env['BRICK_HW'] = hw
                vol(shell, 'mute')
                vol(shell, 'unmute')
                self.assertEqual(val('speaker'), '1')
                mk_exec(root / 'brick-hw', 'if [ "$1" = jack-get ]; then echo 0; exit 0; fi; exit 1')
                vol(shell, 'mute')
                vol(shell, 'unmute')
                self.assertEqual(val('speaker'), '0')

    def test_volume_jack_follows_headphones_mute_and_zero_without_touching_the_mixer(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, vol, val, _ = self.a523_fixture(d)
                vol(shell, 'restore')
                self.assertEqual(val('speaker'), '0')
                trace = (root / 'trace').read_text()
                for hp, want in [('1', '1'), ('0', '0'), ('1', '1'), ('0', '0')]:
                    (root / 'headphones').write_text(hp + '\n')
                    vol(shell, 'jack')
                    self.assertEqual(val('speaker'), want, f'headphones={hp}')
                self.assertEqual((root / 'trace').read_text(), trace, 'jack never ramps or switches the mixer')
                # Muted by the FN switch, or a saved level of 0: the amplifier stays off when the headphones go out.
                vol(shell, 'mute')
                vol(shell, 'jack')
                self.assertEqual(val('speaker'), '1')
                vol(shell, 'unmute')
                self.assertEqual(val('speaker'), '0')
                vol(shell, '0')
                (root / 'headphones').write_text('0\n')
                vol(shell, 'jack')
                self.assertEqual(val('speaker'), '1')
                # Missing amplifier file: not an error, nothing created.
                env['BRICK_SPEAKER'] = str(root / 'no-speaker')
                vol(shell, 'jack')
                self.assertFalse((root / 'no-speaker').exists())

    def test_jack_removal_during_suspend_cannot_turn_the_amplifier_on(self):
        for shell in shells():
            with tempfile.TemporaryDirectory() as d:
                root, env, vol, val, _ = self.a523_fixture(d)
                env['BRICK_SUSPEND_RUN'] = d
                lock = root / 'brick-suspend.lock'
                lock.mkdir()
                (lock / 'amp-off').touch()
                (root / 'speaker').write_text('1')
                vol(shell, 'jack')
                self.assertEqual(val('speaker'), '1')
                (lock / 'amp-off').unlink()
                vol(shell, 'jack')
                self.assertEqual(val('speaker'), '0')

    def test_volume_jack_does_nothing_on_a133p_boards(self):
        for device in ('brick', 'brickpro', 'smartpro'):
            with self.subTest(device=device), tempfile.TemporaryDirectory() as d:
                root, env, vol, val, _ = self.a523_fixture(d, device=device)
                (root / 'speaker').write_text('7\n')
                (root / 'headphones').write_text('1\n')
                vol(['sh'], 'jack')
                self.assertEqual(val('speaker'), '7')
                self.assertFalse((root / 'trace').exists())
                self.assertFalse((root / 'errors').exists())

    def suspend_fixture(self, d, device='smartpros', counter='sysfs', wifi=True, fail_first=0, enter_rc_after=0):
        """A synthetic Smart Pro S root for brick-suspend. counter: 'sysfs', 'debugfs' or 'none'. The fake kernel entry fails
        (exit 1, counter unchanged) `fail_first` times, then sleeps (counter +1 when there is one) and exits `enter_rc_after`."""
        root = Path(d)
        for p in ['sys/power', 'sys/class/rtc/rtc0', 'sys/class/backlight/backlight0', 'tmp/pocket-ui', 'bin', 'path',
                  'sys/class/thermal/cooling_device0', 'sys/class/led_anim', 'sys/class/speaker', 'sys/class/net/wlan0',
                  'sys/class/rfkill/rfkill0', 'sys/class/rfkill/rfkill1', 'state', 'sockets']:
            (root / p).mkdir(parents=True, exist_ok=True)
        (root / 'sys/power/state').write_text('freeze mem\n')
        (root / 'sys/class/rtc/rtc0/wakealarm').write_text('0\n')
        (root / 'sys/class/rtc/rtc0/since_epoch').write_text('1000\n')
        stats = None
        if counter == 'sysfs':
            (root / 'sys/power/suspend_stats').mkdir()
            stats = root / 'sys/power/suspend_stats/success'
            stats.write_text('5\n')
        elif counter == 'debugfs':
            (root / 'sys/kernel/debug').mkdir(parents=True)
            stats = root / 'sys/kernel/debug/suspend_stats'
            stats.write_text('success: 5\nfail: 0\n')
        (root / 'sys/class/backlight/backlight0/brightness').write_text('175\n')
        (root / 'sys/class/thermal/cooling_device0/max_state').write_text('31')
        (root / 'sys/class/thermal/cooling_device0/cur_state').write_text('17\n')
        for f, v in [('max_scale', '60'), ('enable', '1'), ('effect_l', '4'), ('effect_rgb_hex_l', '3c0000')]:
            (root / 'sys/class/led_anim' / f).write_text(v + '\n')
        (root / 'sys/class/speaker/mute').write_text('0\n')
        for i, kind in [(0, 'bluetooth'), (1, 'wlan')]:
            (root / f'sys/class/rfkill/rfkill{i}/type').write_text(kind + '\n')
            (root / f'sys/class/rfkill/rfkill{i}/soft').write_text('0\n')
        calls = root / 'calls'
        b = lambda name, body: mk_exec(root / 'bin' / name, body)
        # Never a module unload: a fake rmmod/modprobe first on PATH records any call.
        mk_exec(root / 'path/rmmod', f'echo "rmmod $*" >>"{calls}"')
        mk_exec(root / 'path/modprobe', f'echo "modprobe $*" >>"{calls}"')
        if stats is None:
            bump = ''
        elif counter == 'sysfs':
            bump = f'n=$(cat "{stats}"); echo $((n+1)) >"{stats}"\n'
        else:
            bump = f"n=$(sed -n 's/^success: *//p' \"{stats}\"); echo \"success: $((n+1))\" >\"{stats}\"\n"
        sysr = root / 'sys/class'
        enter = (
            f'a=$(cat "{root}/attempts" 2>/dev/null || echo 0); a=$((a+1)); echo $a >"{root}/attempts"\n'
            f'echo "enter bl=$(cat {sysr}/backlight/backlight0/brightness) spk=$(cat {sysr}/speaker/mute) '
            f'fan=$(cat {sysr}/thermal/cooling_device0/cur_state) scale=$(cat {sysr}/led_anim/max_scale) '
            f'enable=$(cat {sysr}/led_anim/enable) effect=$(cat {sysr}/led_anim/effect_l) '
            f'wlan=$(cat {sysr}/rfkill/rfkill1/soft) bt=$(cat {sysr}/rfkill/rfkill0/soft)" >>"{calls}"\n'
            f'[ "$a" -gt {fail_first} ] || exit 1\n'
            + bump +
            f'exit {enter_rc_after}'
        )
        env = dict(
            os.environ,
            PATH=f'{root / "path"}:{os.environ.get("PATH", "/usr/bin:/bin")}',
            POCKETUI_DEVICE=device,
            BRICK_SUSPEND_ROOT=str(root),
            BRICK_BACKLIGHT0=str(root / 'sys/class/backlight/backlight0'),
            BRICK_BT=b('bt', 'exit 1'),
            BRICK_UBUS=str(root / 'bin/missing-ubus'),
            BRICK_WPA_INIT=str(root / 'bin/missing-wpa-init'),
            BRICK_WPA_SUPPLICANT=b('wpa_supplicant', f'echo "wpa_supplicant $*" >>"{calls}"'),
            BRICK_WPA_CLI=b('wpa_cli', f'echo "wpa_cli $*" >>"{calls}"'),
            BRICK_WPA_SOCKETS=str(root / 'sockets'),
            BRICK_WPA_CONF_CANDIDATES=f'{root}/missing.conf {root}/second.conf {root}/third.conf',
            BRICK_PIDOF=b('pidof', ('if [ "$1" = wpa_supplicant ]; then echo 42; exit 0; fi; ' if wifi else '') + 'exit 1'),
            BRICK_IFCONFIG=b('ifconfig', f'echo "ifconfig $*" >>"{calls}"'),
            BRICK_KILLALL=b('killall', f'echo "killall $*" >>"{calls}"'),
            BRICK_UDHCPC=b('udhcpc', f'echo "udhcpc $*" >>"{calls}"'),
            BRICK_STATE=str(root / 'state'),
            BRICK_HEADPHONES=str(root / 'headphones'),
            BRICK_SPEAKER_DELAY='0',
            BRICK_SUSPEND_RETRY_DELAY='0',
            BRICK_SYNC='/bin/true',
            BRICK_SUSPEND_SETTLE='0',
            BRICK_SUSPEND_ENTER=b('enter', enter),
            BRICK_HW=str(root / 'bin/missing-brick-hw'),
            BRICK_SUSPEND_LOG=str(root / 'radios.log'),
        )
        for k in ('BRICK_WPA_CONF', 'BRICK_SPEAKER', 'BRICK_COOLING', 'BRICK_LED_ANIM', 'BRICK_RFKILL', 'BRICK_NET_WLAN',
                  'BRICK_SUSPEND_STATS', 'BRICK_SUSPEND_STATS_SYSFS', 'BRICK_VOLUME'):
            env.pop(k, None)

        def run(shell):
            res = subprocess.run(shell + [str(HELPERS / 'brick-suspend')], env=env, capture_output=True, text=True, timeout=20)
            self.assertTrue(wait_gone(root / 'tmp/brick-suspend.lock'), 'the radios come back and the lock goes')
            return res

        return root, env, run

    def test_radio_and_audio_stalls_are_bounded(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, run = self.suspend_fixture(d)
                hw, _ = self.build_brick_hw(root)
                stall = mk_exec(root / 'stall', f'touch "{root}/called"; sleep 6')
                env.update(BRICK_LIMIT=str(hw), BRICK_WPA_CLI=stall, BRICK_DISCONNECT_SECONDS='1')
                start = time.monotonic()
                self.assertEqual(run(shell).returncode, 0)
                self.assertLess(time.monotonic() - start, 4)
                self.assertTrue((root / 'called').exists())
                self.assertIn('ifconfig wlan0 down', (root / 'calls').read_text())
                self.assertEqual((root / 'attempts').read_text().strip(), '1')
                for tool, arg in [('wifictl', 'enable'), ('volume', 'restore')]:
                    (root / 'called').unlink()
                    env.update(BRICK_IFCONFIG=stall, BRICK_AMIXER=stall, BRICK_HELPER_SECONDS='1',
                               BRICK_NET_WLAN=str(root / 'sys/class/net/wlan0'), BRICK_RFKILL=str(root / 'sys/class/rfkill'),
                               BRICK_SPEAKER=str(root / 'sys/class/speaker/mute'))
                    result = subprocess.run(shell + [str(HELPERS / tool), arg], env=env, timeout=4)
                    self.assertTrue((root / 'called').exists())
                    self.assertNotEqual(result.returncode, 0)
                self.assertEqual((root / 'sys/class/speaker/mute').read_text().strip(), '1')

    def test_buildroot_suspend_works_without_ubus_and_uses_backlight0(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, run = self.suspend_fixture(d, counter='debugfs')
                (root / 'second.conf').write_text('network={}\n')
                res = run(shell)
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertEqual((root / 'sys/class/backlight/backlight0/brightness').read_text().strip(), '175')
                log = (root / 'calls').read_text()
                self.assertIn('killall wpa_supplicant', log)
                self.assertIn('ifconfig wlan0 down', log)
                self.assertIn('enter ', log)
                self.assertIn('ifconfig wlan0 up', log)
                self.assertIn(f'wpa_supplicant -B -i wlan0 -c {root}/second.conf -O {root}/sockets -D nl80211', log)

    def test_wake_restores_visible_backlight_and_preserves_non_fan_throttles(self):
        for shell in shells():
            with tempfile.TemporaryDirectory() as d:
                root, env, run = self.suspend_fixture(d)
                bl = root / 'sys/class/backlight/backlight0/brightness'
                bl.write_text('0')
                (root / 'sys/class/thermal/cooling_device0/type').write_text('devfreq-1800000.gpu')
                self.assertEqual(run(shell).returncode, 0)
                self.assertIn('fan=17 ', (root / 'calls').read_text())
                self.assertGreater(int(bl.read_text()), 0)

    def test_suspend_counter_from_sys_power_when_debugfs_is_absent(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, run = self.suspend_fixture(d, counter='sysfs')
                self.assertFalse((root / 'sys/kernel/debug').exists())
                res = run(shell)
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertEqual((root / 'sys/power/suspend_stats/success').read_text().strip(), '6')
                self.assertIn('resumed', res.stderr)
                self.assertEqual((root / 'attempts').read_text().strip(), '1')
                # A sleep the write calls an error while the counter moved is still a sleep, and is not repeated.
                root2, env2, run2 = self.suspend_fixture(Path(d) / 'b', counter='sysfs', enter_rc_after=1)
                res = run2(shell)
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertEqual((root2 / 'attempts').read_text().strip(), '1')

    def test_suspend_without_any_counter_trusts_the_write_status_on_smartpros_only(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, run = self.suspend_fixture(d, counter='none')
                res = run(shell)
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertIn('no kernel suspend counter', res.stderr)
                root2, env2, run2 = self.suspend_fixture(Path(d) / 'b', counter='none', enter_rc_after=1)
                res = run2(shell)
                self.assertEqual(res.returncode, 1)
                self.assertEqual((root2 / 'attempts').read_text().strip(), '5', 'a refused write is tried five times')
                # The A133P boards keep refusing without a counter (and never reach the kernel).
                root3, env3, run3 = self.suspend_fixture(Path(d) / 'c', device='brick', counter='none', wifi=False)
                res = run3(shell)
                self.assertEqual(res.returncode, 1)
                self.assertIn('kernel suspend counter is unavailable', res.stderr)
                self.assertFalse((root3 / 'attempts').exists())

    def test_busy_mem_write_is_retried_until_the_kernel_sleeps(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, run = self.suspend_fixture(d, counter='sysfs', fail_first=2)
                res = run(shell)
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertEqual((root / 'attempts').read_text().strip(), '3')
                self.assertEqual((root / 'sys/power/suspend_stats/success').read_text().strip(), '6')
                self.assertEqual(res.stderr.count('trying again'), 2)
                # Five refusals: awake again with everything restored, exit 1.
                root2, env2, run2 = self.suspend_fixture(Path(d) / 'b', counter='sysfs', fail_first=9)
                res = run2(shell)
                self.assertEqual(res.returncode, 1)
                self.assertEqual((root2 / 'attempts').read_text().strip(), '5')
                self.assertEqual((root2 / 'sys/class/backlight/backlight0/brightness').read_text().strip(), '175')
                # The A133P boards are as patient: the same kernel refusal right after the Power key's release.
                root3, env3, run3 = self.suspend_fixture(Path(d) / 'c', device='brick', counter='debugfs', fail_first=2, wifi=False)
                (root3 / 'panel').write_text('175\n')
                env3['BRICK_HW'] = mk_exec(root3 / 'bin/hw', f'case "$1" in bl-get) cat "{root3}/panel";; bl-set) echo "$2" >"{root3}/panel";; esac')
                res = run3(shell)
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertEqual((root3 / 'attempts').read_text().strip(), '3')

    def test_a_refused_sleep_from_a_dark_panel_leaves_it_dark(self):
        # Sleep after a while without input starts with the panel at 0; nobody is there to see a refused one.
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, run = self.suspend_fixture(d, fail_first=9)
                bl = root / 'sys/class/backlight/backlight0/brightness'
                bl.write_text('0\n')
                self.assertEqual(run(shell).returncode, 1)
                self.assertEqual(bl.read_text().strip(), '0')

    def test_fan_leds_and_speaker_are_off_during_sleep_and_restored_after(self):
        for shell in shells():
            # A saved level of 0 is the card's volume helper speaking (`volume jack`): it keeps the amplifier off too.
            for headphones, muted, level, want_speaker in [('0', False, None, '0'), ('1', False, None, '1'),
                                                           ('0', True, None, '1'), ('0', False, '0', '1')]:
                with self.subTest(shell=shell, headphones=headphones, muted=muted, level=level), tempfile.TemporaryDirectory() as d:
                    root, env, run = self.suspend_fixture(d, counter='sysfs')
                    (root / 'second.conf').write_text('network={}\n')
                    (root / 'headphones').write_text(headphones + '\n')
                    if muted:
                        (root / 'state/brick-muted').touch()
                    if level is not None:
                        (root / 'state/brick-volume-curve3').write_text(level + '\n')
                    res = run(shell)
                    self.assertEqual(res.returncode, 0, res.stderr)
                    enter = [l for l in (root / 'calls').read_text().splitlines() if l.startswith('enter ')]
                    self.assertEqual(enter, ['enter bl=0 spk=1 fan=0 scale=0 enable=0 effect=4 wlan=1 bt=0'])
                    cls = root / 'sys/class'
                    self.assertEqual((cls / 'backlight/backlight0/brightness').read_text().strip(), '175')
                    self.assertEqual((cls / 'thermal/cooling_device0/cur_state').read_text().strip(), '17')
                    self.assertEqual((cls / 'led_anim/max_scale').read_text().strip(), '60')
                    self.assertEqual((cls / 'led_anim/enable').read_text().strip(), '1')
                    self.assertEqual((cls / 'led_anim/effect_l').read_text().strip(), '4', 'effect_<z> is never written')
                    self.assertEqual((cls / 'speaker/mute').read_text().strip(), want_speaker)
                    self.assertEqual(sorted(p.name for p in (root / 'tmp').iterdir()), ['pocket-ui'], 'no saved values left behind')
            # Without the volume helper the same rule holds (the helper's own fallback).
            with self.subTest(shell=shell, volume='missing'), tempfile.TemporaryDirectory() as d:
                root, env, run = self.suspend_fixture(d, counter='sysfs')
                env['BRICK_VOLUME'] = str(root / 'no-volume')
                (root / 'headphones').write_text('1\n')
                self.assertEqual(run(shell).returncode, 0)
                self.assertEqual((root / 'sys/class/speaker/mute').read_text().strip(), '1')
                (root / 'headphones').write_text('0\n')
                self.assertEqual(run(shell).returncode, 0)
                self.assertEqual((root / 'sys/class/speaker/mute').read_text().strip(), '0')

    def test_wifi_teardown_and_return_on_buildroot(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, run = self.suspend_fixture(d, counter='sysfs')
                (root / 'second.conf').write_text('network={}\n')
                (root / 'third.conf').write_text('network={}\n')
                res = run(shell)
                self.assertEqual(res.returncode, 0, res.stderr)
                calls = (root / 'calls').read_text().splitlines()
                enter = next(i for i, l in enumerate(calls) if l.startswith('enter '))
                before, after = calls[:enter], calls[enter + 1:]
                self.assertEqual(before, [
                    f'wpa_cli -p {root}/sockets -i wlan0 disconnect',
                    'killall wpa_supplicant',
                    'killall udhcpc',
                    'ifconfig wlan0 down',
                ])
                self.assertEqual(after, [
                    'ifconfig wlan0 up',
                    f'wpa_supplicant -B -i wlan0 -c {root}/second.conf -O {root}/sockets -D nl80211',
                    'udhcpc -i wlan0 -b',
                ])
                self.assertIn('wlan=1 bt=0', calls[enter], 'only the WLAN entry is soft-blocked')
                self.assertEqual((root / 'sys/class/rfkill/rfkill1/soft').read_text().strip(), '0')
                self.assertEqual((root / 'sys/class/rfkill/rfkill0/soft').read_text().strip(), '0')
                self.assertFalse(any(l.startswith(('rmmod', 'modprobe')) for l in calls), 'the AIC8800 modules stay loaded')

    def test_suspend_wpa_conf_falls_back_to_a_generated_one(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, run = self.suspend_fixture(d, counter='sysfs')
                self.assertEqual(run(shell).returncode, 0)
                conf = root / 'state/wpa_supplicant.conf'
                self.assertEqual(conf.read_text(),
                                 f'ctrl_interface={root}/sockets\nupdate_config=1\ndisable_scan_offload=1\n')
                self.assertIn(f'wpa_supplicant -B -i wlan0 -c {conf} -O {root}/sockets -D nl80211',
                              (root / 'calls').read_text())

    def test_wpa_conf_helper_probes_in_order_and_never_replaces_saved_networks(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                cands = [root / 'a.conf', root / 'b.conf', root / 'c.conf']
                env = dict(os.environ, BRICK_WPA_CONF_CANDIDATES=' '.join(map(str, cands)),
                           BRICK_WPA_SOCKETS=str(root / 'sock'))
                env.pop('BRICK_WPA_CONF', None)
                probe = '. "$1"; brick_wpa_conf "$2"; printf "%s|%s" "$WPA_CONF" "$WPA_SOCKETS"'
                ask = lambda e=env: subprocess.check_output(
                    shell + ['-c', probe, 'sh', str(HELPERS / 'brick-buildroot-wifi'), str(root / 'state')], env=e, text=True)
                cands[2].write_text('x\n')
                self.assertEqual(ask(), f'{cands[2]}|{root}/sock')
                self.assertTrue((root / 'sock').is_dir())
                cands[1].write_text('x\n')
                self.assertEqual(ask(), f'{cands[1]}|{root}/sock')
                cands[0].write_text('x\n')
                self.assertEqual(ask(), f'{cands[0]}|{root}/sock')
                self.assertEqual(ask(dict(env, BRICK_WPA_CONF=str(root / 'given.conf'))), f'{root}/given.conf|{root}/sock')
                for c in cands:
                    c.unlink()
                self.assertEqual(ask(), f'{root}/state/wpa_supplicant.conf|{root}/sock')
                (root / 'state/wpa_supplicant.conf').write_text('network={ssid="home"}\n')
                self.assertEqual(ask(), f'{root}/state/wpa_supplicant.conf|{root}/sock')
                self.assertEqual((root / 'state/wpa_supplicant.conf').read_text(), 'network={ssid="home"}\n')
                # The firmware's defaults (the folder itself is not made by a non-root test user).
                if os.geteuid() != 0:
                    e = dict(env)
                    e.pop('BRICK_WPA_SOCKETS')
                    e['BRICK_WPA_CONF_CANDIDATES'] = str(root / 'none.conf')
                    (root / 'state/wpa_supplicant.conf').unlink()
                    self.assertEqual(ask(e), f'{root}/state/wpa_supplicant.conf|/etc/wifi/sockets')
                    self.assertEqual((root / 'state/wpa_supplicant.conf').read_text(),
                                     'ctrl_interface=/etc/wifi/sockets\nupdate_config=1\ndisable_scan_offload=1\n')

    def test_wifictl_and_bluetooth_aic8800_and_portmaster_env(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                calls = root / 'calls'
                (root / 'rfkill0').mkdir()
                (root / 'rfkill0/type').write_text('wlan\n')
                (root / 'rfkill0/soft').write_text('1\n')
                (root / 'wpa.conf').write_text('network={}\n')
                (root / 'route').write_text('Iface\tDestination\n')

                def mk(name, body):
                    return mk_exec(root / name, body)

                env = dict(
                    os.environ,
                    POCKETUI_DEVICE='smartpros',
                    BRICK_RFKILL=str(root),
                    BRICK_STATE=str(root / 'state'),
                    BRICK_NET_WLAN=str(root / 'missing-wlan0'),
                    BRICK_PROC_ROUTE=str(root / 'route'),
                    BRICK_WPA_INIT=str(root / 'missing-init'),
                    BRICK_WPA_SUPPLICANT=mk('wpa_supplicant', f'echo "wpa $*" >>"{calls}"'),
                    BRICK_WPA_CONF=str(root / 'wpa.conf'),
                    BRICK_WPA_SOCKETS=str(root / 'sockets'),
                    BRICK_MODPROBE=mk('modprobe', f'echo "modprobe $*" >>"{calls}"'),
                    BRICK_IFCONFIG=mk('ifconfig', f'echo "ifconfig $*" >>"{calls}"'),
                    BRICK_UDHCPC=mk('udhcpc', f'echo "udhcpc $*" >>"{calls}"'),
                    BRICK_PIDOF=mk('pidof', 'exit 1'),
                    BRICK_KILLALL=mk('killall', f'echo "killall $*" >>"{calls}"'),
                )
                subprocess.run(shell + [str(HELPERS / 'wifictl'), 'enable'], env=env, check=True)
                log = calls.read_text()
                self.assertIn('modprobe aic8800_bsp', log)
                self.assertIn('modprobe aic8800_fdrv', log)
                self.assertIn(f'wpa -B -i wlan0 -c {root}/wpa.conf -O {root}/sockets -D nl80211', log)
                self.assertTrue((root / 'sockets').is_dir())
                self.assertEqual((root / 'rfkill0/soft').read_text().strip(), '0')

                # Without BRICK_WPA_CONF: the firmware's places in order, else a generated configuration.
                del env['BRICK_WPA_CONF']
                cands = [root / 'fw1.conf', root / 'fw2.conf', root / 'fw3.conf']
                env['BRICK_WPA_CONF_CANDIDATES'] = ' '.join(map(str, cands))
                for present, want in [((2,), cands[2]), ((1, 2), cands[1]), ((0, 1, 2), cands[0]), ((), root / 'state/wpa_supplicant.conf')]:
                    for c in cands:
                        c.unlink(missing_ok=True)
                    for i in present:
                        cands[i].write_text('network={}\n')
                    calls.write_text('')
                    subprocess.run(shell + [str(HELPERS / 'wifictl'), 'enable'], env=env, check=True)
                    self.assertIn(f'wpa -B -i wlan0 -c {want} -O {root}/sockets -D nl80211', calls.read_text())
                self.assertEqual((root / 'state/wpa_supplicant.conf').read_text(),
                                 f'ctrl_interface={root}/sockets\nupdate_config=1\ndisable_scan_offload=1\n')
                if os.geteuid() != 0:
                    # The firmware's socket folder by default (not made by a non-root test user, still passed).
                    e = dict(env)
                    e.pop('BRICK_WPA_SOCKETS')
                    calls.write_text('')
                    subprocess.run(shell + [str(HELPERS / 'wifictl'), 'enable'], env=e, check=True)
                    self.assertIn('-O /etc/wifi/sockets -D nl80211', calls.read_text())

                # The A133P boards: the old command line, no probing, no extra options.
                e = dict(env, POCKETUI_DEVICE='brick', BRICK_WPA_CONF=str(root / 'wpa.conf'))
                calls.write_text('')
                subprocess.run(shell + [str(HELPERS / 'wifictl'), 'enable'], env=e, check=True)
                self.assertIn(f'wpa -B -i wlan0 -c {root}/wpa.conf\n', calls.read_text())
                self.assertNotIn('modprobe', calls.read_text())

        # PortMaster device-env.sh reports A523 / mali / 1280x720 / wide for smartpros.
        cmd = '. "$1" || exit; printf "%s|%s|%s|%s|%s|%s" "$DEVICE_NAME" "$DEVICE_CPU" "$GPU_DRIVER" "$ANALOG_STICKS" "$DISPLAY_WIDTH" "$DEVICE_CAPABILITIES"'
        out = subprocess.check_output(
            ['sh', '-c', cmd, 'sh', str(PORTMASTER_ENV)],
            env={**os.environ, 'POCKETUI_DEVICE': 'smartpros'},
            text=True,
        )
        name, cpu, gpu, sticks, width, caps = out.split('|')
        self.assertEqual((name, cpu, gpu, sticks, width), ('trimui-smart-pro-s', 'A523', 'mali', '2', '1280'))
        self.assertIn('wide', caps.split())
        self.assertIn('analog_2', caps.split())

    def bluetooth_attach_run(self, shell, d, device):
        """`brick-bluetooth run` up to the chip's attach with every firmware tool a stub; returns the stubs' calls in order."""
        import socket
        root = Path(d)
        calls = root / 'calls'
        for p in ['state', 'rfkill/rfkill0', 'card']:
            (root / p).mkdir(parents=True, exist_ok=True)
        (root / 'rfkill/rfkill0/type').write_text('bluetooth\n')
        (root / 'rfkill/rfkill0/state').write_text('0\n')
        (root / 'btwrite').write_text('0\n')
        bus = socket.socket(socket.AF_UNIX)
        bus.bind(str(root / 'bus'))
        self.addCleanup(bus.close)
        hci = root / 'hci0'
        env = dict(
            os.environ,
            BRICK_DATA=str(root / 'card'), BRICK_RUN=str(root / 'run'), BRICK_STATE=str(root / 'state'),
            BRICK_BT_STORE=str(root / 'store'), BRICK_BT_HCI=str(hci), BRICK_RFKILL=str(root / 'rfkill'),
            BRICK_BT_BUS=str(root / 'bus'), BRICK_BT_PIDOF='/bin/false', BRICK_BT_ATTACH_PIDOF='/bin/false',
            BRICK_HCICONFIG='/bin/true', BRICK_BT_MOUNT='/bin/true', BRICK_BT_UMOUNT='/bin/true',
            BRICK_BT_WRITE=str(root / 'btwrite'), BRICK_BT_TIMEOUT='2',
            BRICK_BT_CTL=mk_exec(root / 'bluetoothctl', 'exit 1'),
            BRICK_BT_DAEMON=mk_exec(root / 'bluetoothd', 'exit 0'),
            BRICK_BT_ATTACH=mk_exec(root / 'hciattach', f'echo "attach $*" >>"{calls}"; mkdir -p "{hci}"'),
            BRICK_MODPROBE=mk_exec(root / 'modprobe', f'echo "modprobe $*" >>"{calls}"'),
            POCKETUI_DEVICE=device,
        )
        subprocess.run(shell + [str(HELPERS / 'brick-bluetooth'), 'run'], env=env, capture_output=True, timeout=30)
        return calls.read_text().splitlines() if calls.exists() else []

    def test_bluetooth_loads_aic8800_bsp_fdrv_btlpm_in_order_before_attach(self):
        for shell in shells():
            with self.subTest(shell=shell, device='smartpros'), tempfile.TemporaryDirectory() as d:
                self.assertEqual(self.bluetooth_attach_run(shell, d, 'smartpros'), [
                    'modprobe aic8800_bsp', 'modprobe aic8800_fdrv', 'modprobe aic8800_btlpm', 'attach -n ttyAS1 aic',
                ])
                self.assertEqual((Path(d) / 'btwrite').read_text().strip(), '0')
                self.assertEqual((Path(d) / 'rfkill/rfkill0/state').read_text().strip(), '0')
            with self.subTest(shell=shell, device='brick'), tempfile.TemporaryDirectory() as d:
                self.assertEqual(self.bluetooth_attach_run(shell, d, 'brick'), ['attach -n ttyS1 xradio'])

    # ---- brick-hw jack-get / jack-watch ------------------------------------------------------------------------------------
    def build_brick_hw(self, root):
        cc = host_cc()
        if not cc:
            self.skipTest('no host C compiler')
        bin_path = root / 'brick-hw'
        subprocess.run([cc, '-O2', '-Wall', '-Werror', '-o', str(bin_path), str(BRICK_HW_C)], check=True)
        shim_c = root / 'fake_evdev.c'
        shim_c.write_text(FAKE_EVDEV_C)
        shim = root / 'fake_evdev.so'
        subprocess.run([cc, '-O2', '-Wall', '-shared', '-fPIC', '-o', str(shim), str(shim_c), '-ldl'], check=True)
        return bin_path, shim

    def test_brick_hw_jack_get_finds_audiocodec_headphones_and_reads_the_switch(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            hw, shim = self.build_brick_hw(root)
            sysfs = root / 'input'
            for ev, name in [('event0', 'axp2202-pek'), ('event1', 'sunxi-keyboard'), ('event987', 'audiocodec Headphones')]:
                (sysfs / ev / 'device').mkdir(parents=True)
                (sysfs / ev / 'device/name').write_text(name + '\n')
            base = dict(os.environ, BRICK_INPUT_SYS=str(sysfs))
            base.pop('BRICK_JACK_DEV', None)
            # The search: the node named "audiocodec Headphones" (event987, absent on this computer: its open fails by that name).
            res = subprocess.run([str(hw), 'jack-get'], env=base, capture_output=True, text=True)
            self.assertEqual(res.returncode, 1)
            self.assertIn('/dev/input/event987', res.stderr)
            # No such device: a clear message, exit 1.
            (sysfs / 'event987/device/name').write_text('something else\n')
            res = subprocess.run([str(hw), 'jack-get'], env=base, capture_output=True, text=True)
            self.assertEqual(res.returncode, 1)
            self.assertIn('no input device named audiocodec Headphones', res.stderr)
            # A device that cannot answer EVIOCGSW (a plain file): exit 1, nothing printed.
            node = root / 'event-node'
            node.write_text('')
            res = subprocess.run([str(hw), 'jack-get'], env=dict(base, BRICK_JACK_DEV=str(node)), capture_output=True, text=True)
            self.assertEqual((res.returncode, res.stdout), (1, ''))
            self.assertIn('cannot read the headphone switch', res.stderr)
            # EVIOCGSW answered (through the preload): 1 plugged in, 0 out.
            for state in ('1', '0'):
                env = dict(base, BRICK_JACK_DEV=str(node), LD_PRELOAD=str(shim), FAKE_SW=state)
                out = subprocess.check_output([str(hw), 'jack-get'], env=env, text=True)
                self.assertEqual(out.strip(), state)

    def test_brick_hw_jack_watch_publishes_changes_and_runs_volume_jack(self):
        with tempfile.TemporaryDirectory() as d:
            root = Path(d)
            hw, shim = self.build_brick_hw(root)
            fifo = root / 'jack-events'
            os.mkfifo(fifo)
            hp = root / 'headphones'
            log = root / 'cmd.log'
            cmd = mk_exec(root / 'volume', f'echo "$# $1 hp=$(cat "{hp}")" >>"{log}"')
            env = dict(os.environ, BRICK_JACK_DEV=str(fifo), BRICK_HEADPHONES=str(hp), BRICK_JACK_CMD=cmd,
                       LD_PRELOAD=str(shim), FAKE_SW='1')
            proc = subprocess.Popen([str(hw), 'jack-watch'], env=env, stderr=subprocess.PIPE, text=True)
            try:
                w = os.open(fifo, os.O_WRONLY)

                def event(type_, code, value):
                    os.write(w, struct.pack('@llHHi', 0, 0, type_, code, value))

                def wait_lines(n):
                    deadline = time.monotonic() + 5
                    while time.monotonic() < deadline:
                        lines = log.read_text().splitlines() if log.exists() else []
                        if len(lines) >= n:
                            return lines
                        time.sleep(0.02)
                    return log.read_text().splitlines() if log.exists() else []

                self.assertEqual(wait_lines(1), ['1 jack hp=1'], 'the state at start, then the command')
                event(EV_SW, SW_HEADPHONE_INSERT, 0); event(EV_SYN, 0, 0)
                self.assertEqual(wait_lines(2)[1:], ['1 jack hp=0'])
                event(EV_SW, SW_HEADPHONE_INSERT, 0); event(EV_SYN, 0, 0)   # no change: no command
                event(EV_SW, 4, 1); event(EV_SYN, 0, 0)                      # the microphone switch is not ours
                event(EV_SW, SW_HEADPHONE_INSERT, 1); event(EV_SYN, 0, 0)
                self.assertEqual(wait_lines(3)[2:], ['1 jack hp=1'])
                time.sleep(0.2)
                self.assertEqual(len(log.read_text().splitlines()), 3)
                self.assertEqual(hp.read_text(), '1\n')
                self.assertFalse(Path(str(hp) + '.tmp').exists())
                os.close(w)
            finally:
                proc.terminate()
                proc.communicate(timeout=5)

    # ---- start.sh: GL on the Smart Pro S, the jack watcher -------------------------------------------------------------------
    def gl_harness(self, shell, root, board, egl_rc=0, extra_env=None, starting='4242'):
        """Runs start.sh's GL choice (STILL_GL, the probe and its cache) with a fake brick-egl; returns (FBGL, STILL_GL, calls, log)."""
        app = root / 'card/pocket-ui/app'
        calls = root / 'calls'
        mk_exec(app / 'bin/brick-egl', f'echo "brick-egl $*" >>"{calls}"; exit {egl_rc}')
        (app / 'RELEASE').write_text('test-release\n')
        (root / 'state').mkdir(exist_ok=True)
        usr_lib = root / 'usr-lib'
        usr_lib.mkdir(exist_ok=True)
        if not (usr_lib / 'libmali.so.0').exists():
            (usr_lib / 'libmali.so.0').write_text('mali-r32')
        script = (
            'say() { echo "$*" >>"$LOG"; }\n'
            + start_block('file_stamp() {', 'glibc_cache_key() {')
            + f'BOARD={board}; D={root}/card/pocket-ui; P=$D/app; STATE={root}/state; LOG={root}/boot.log; FB=/dev/fb0\n'
            + f'USR_LIB={usr_lib}; STARTING={starting}\n'
            + f'stop_starting() {{ echo "stop_starting $STARTING" >>"{calls}"; STARTING=; }}\n'
            + start_block('GL_WINDOW=${POCKET_GL_WINDOW:-null}', '# pocket-fb itself in the background')
            + start_block('gl_lib_hash() {', "# Each run's own files")
            + 'printf "%s\\n%s\\n" "$FBGL" "$STILL_GL"\n'
        )
        env = dict(os.environ, BRICK_KERNEL='5.15.147')
        for k in ('POCKET_GL_WINDOW', 'POCKET_BRICK_GL', 'BRICK_GL_LIB', 'BRICK_GL_PROBE_SECONDS'):
            env.pop(k, None)
        env.update(extra_env or {})
        if calls.exists():
            calls.unlink()
        out = subprocess.check_output(shell + ['-c', script], env=env, text=True, timeout=30)
        fbgl, still = out.split('\n')[:2]
        return (fbgl, still, calls.read_text().splitlines() if calls.exists() else [],
                (root / 'boot.log').read_text() if (root / 'boot.log').exists() else '')

    def test_start_gl_uses_gbm_on_smartpros_and_falls_back_to_the_cpu_copy(self):
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                fbgl, still, calls, log = self.gl_harness(shell, root, 'smartpros')
                self.assertEqual(fbgl, '--gl --gl-window gbm --gl-trust')
                self.assertEqual(still, '--gl --gl-window gbm')
                self.assertEqual(calls, ['stop_starting 4242', 'brick-egl --probe --window gbm --size 1280x720'],
                                 'the start picture (DRM master) ends before the probe')
                self.assertIn('GL: the probe works', log)
                self.assertIn('Smart Pro S: display path GBM (--gl --gl-window gbm --gl-trust)', log)
                # Cached: no probe, the same window.
                fbgl, _, calls, log = self.gl_harness(shell, root, 'smartpros')
                self.assertEqual((fbgl, calls), ('--gl --gl-window gbm --gl-trust', []))
                self.assertIn('GL: probe cached', log)
                self.assertIn('Smart Pro S: display path GBM cached (--gl --gl-window gbm --gl-trust)', log)
                # Another Mali library: probed again.
                (root / 'usr-lib/libmali.so.0').write_text('mali-r32-newer-firmware')
                _, _, calls, _ = self.gl_harness(shell, root, 'smartpros')
                self.assertIn('brick-egl --probe --window gbm --size 1280x720', calls)
                # A failed probe: FBGL empty (pocket-fb copies to /dev/fb0), said in boot.log, cache dropped.
                (root / 'usr-lib/libmali.so.0').write_text('mali-broken')
                fbgl, still, calls, log = self.gl_harness(shell, root, 'smartpros', egl_rc=7)
                self.assertEqual(still, '')
                self.assertEqual(fbgl, '')
                self.assertIn('brick-egl --probe --window gbm --size 1280x720', calls)
                self.assertIn('GL: the probe failed (exit 7): CPU copy', log)
                self.assertIn('Smart Pro S falls back to the CPU copy on /dev/fb0 (drmfb)', log)
                self.assertFalse((root / 'state/gl-probe-ok').exists())
                # POCKET_GL_WINDOW overrides; POCKET_BRICK_GL=0 keeps everything off.
                fbgl, still, calls, _ = self.gl_harness(shell, root, 'smartpros', extra_env={'POCKET_GL_WINDOW': 'null'})
                self.assertEqual((fbgl, still), ('--gl --gl-window null --gl-trust', '--gl --gl-window null'))
                self.assertIn('brick-egl --probe --window null --size 1280x720', calls)
                fbgl, still, calls, log = self.gl_harness(shell, root, 'smartpros', extra_env={'POCKET_BRICK_GL': '0'})
                self.assertEqual((fbgl, still, calls), ('', '', []))
                self.assertIn('Smart Pro S: display path drmfb (/dev/fb0, GL disabled by choice)', log)

    def test_start_gl_command_lines_unchanged_on_a133p_boards(self):
        for shell in shells():
            for board, want_fbgl, want_still, stops in [
                ('brick', '--gl --gl-window null ', '', []),
                ('brickpro', '--gl --gl-window null ', '', []),
                ('smartpro', '--gl --gl-window null --gl-trust', '--gl --gl-window null', ['stop_starting 4242']),
            ]:
                with self.subTest(shell=shell, board=board), tempfile.TemporaryDirectory() as d:
                    fbgl, still, calls, log = self.gl_harness(shell, Path(d), board)
                    self.assertEqual((fbgl, still), (want_fbgl, want_still))
                    self.assertEqual(calls, stops + ['brick-egl --probe --window null'])
                    fbgl, _, calls, log = self.gl_harness(shell, Path(d), board, egl_rc=3)
                    self.assertNotIn('Smart Pro S', log)

    def test_start_runs_jack_watch_with_volume_on_smartpros_only(self):
        for shell in shells():
            for board, want in [
                ('smartpros', ['slider-watch slider=volume jack=', 'jack-watch slider= jack=volume']),
                ('brick', ['slider-watch slider=volume jack=']),
                ('brickpro', ['slider-watch slider=volume jack=']),
                ('smartpro', []),
            ]:
                with self.subTest(shell=shell, board=board), tempfile.TemporaryDirectory() as d:
                    root = Path(d)
                    app = root / 'app'
                    calls = root / 'calls'
                    mk_exec(app / 'bin/brick-hw',
                            f'echo "$1 slider=${{BRICK_SLIDER_CMD##*/}} jack=${{BRICK_JACK_CMD##*/}}" >>"{calls}"; exec sleep 30')
                    mk_exec(app / 'hwroot/usr/bin/volume', 'exit 0')
                    (root / 'run').mkdir()
                    (root / 'run/brick-headphones').write_text('1\n')
                    # The launcher's own ending (an update's exit 75, a failure picture) stops the watcher with the others,
                    # also with the empty HWPID every Smart Pro S has (dash's kill would give up on an empty argument).
                    stop = re.search(r'^ *(kill \$\{HWPID:\+"\$HWPID"\} .*)$', START_SH.read_text(), re.M).group(1)
                    script = (
                        f'say() {{ :; }}; BOARD={board}; P={app}; RUN={root}/run; LOG={root}/boot.log; VOLUMEPID=; SSHSTOPPID=\n'
                        f'HWPID=; POWERPID=; NETPID=\n'
                        + start_block("# Smart Pro S: the headphone jack's state", '# The Settings writer uses')
                        + start_block('# Brick and Brick Pro share', '[ -z "$SSHSTOPPID" ]')
                        + 'printf "%s|%s\\n" "${BRICK_HEADPHONES:-}" "$JACKPID"\n'
                        # Both watchers have started (their stand-in noted it) before the launcher ends them.
                        + f'n=0; while [ "$(cat "{calls}" 2>/dev/null | wc -l)" -lt {len(want)} ] && [ $n -lt 200 ]; do sleep 0.05; n=$((n+1)); done\n'
                        + stop + '\n'
                        # A killed child stays a zombie until reaped: only a live state (not Z) counts as running.
                        + 'state() { st=; [ -z "$JACKPID" ] || st=$(cut -d" " -f3 /proc/$JACKPID/stat 2>/dev/null); }\n'
                        + 'n=0; state; while [ -n "$st" ] && [ "$st" != Z ] && [ $n -lt 100 ]; do sleep 0.05; n=$((n+1)); state; done\n'
                        + 'case "$st" in ""|Z) echo gone ;; *) echo alive ;; esac\n'
                        + 'kill $SLIDERPID $JACKPID 2>/dev/null; true\n'
                    )
                    env = dict(os.environ)
                    env.pop('BRICK_HEADPHONES', None)
                    out = subprocess.check_output(shell + ['-c', script], env=env, text=True, timeout=30).splitlines()
                    hp, jackpid = out[0].split('|')
                    self.assertEqual(out[-1], 'gone', 'the jack watcher ends with the launcher')
                    got = sorted(calls.read_text().splitlines()) if calls.exists() else []
                    self.assertEqual(got, sorted(want))
                    if board == 'smartpros':
                        self.assertEqual(hp, f'{root}/run/brick-headphones')
                        self.assertTrue(jackpid.isdigit())
                        self.assertFalse((root / 'run/brick-headphones').exists(), "an earlier run's jack state is dropped")
                    else:
                        self.assertEqual((hp, jackpid), ('', ''))
                        self.assertTrue((root / 'run/brick-headphones').exists())

    def test_start_mali_symlinks_follow_the_library_that_exists(self):
        for shell in shells():
            for present, want in [
                (['libmali.so.0'], 'libmali.so.0'),
                (['libmali.so.0.32.0'], 'libmali.so.0.32.0'),
                (['libmali.so.0', 'libmali.so.0.32.0', 'libGLESv2.so.2'], 'libmali.so.0'),
            ]:
                with self.subTest(shell=shell, present=present), tempfile.TemporaryDirectory() as d:
                    root = Path(d)
                    usr_lib = root / 'usr-lib'
                    usr_lib.mkdir()
                    for f in present:
                        (usr_lib / f).write_text('x')
                    run_dir = root / 'run'
                    script = (f'say() {{ :; }}; BOARD=smartpros; RUN={run_dir}; P={root}/app; FW={root}/fw\n'
                              + start_block('MALI_LIB=', "# The Smart Pro's display")
                              + 'echo "$BASE_LD"\n')
                    self.make_boot_files(root)
                    env = dict(os.environ, BRICK_GPU_DEVFREQ=str(root / 'gpu'), BRICK_USR_LIB=str(usr_lib), BRICK_DRM_DSI=str(root / 'no-dsi'))
                    out = subprocess.check_output(shell + ['-c', script], env=env, text=True).strip()
                    self.assertTrue(out.startswith(f'{run_dir}/lib:'), out)
                    for so in ('libEGL.so.1', 'libGLESv2.so.2', 'libgbm.so.1'):
                        if so in present:
                            self.assertFalse((run_dir / 'lib' / so).exists(), f'{so} is in /usr/lib already')
                        else:
                            self.assertEqual(os.readlink(run_dir / 'lib' / so), str(usr_lib / want))
            with self.subTest(shell=shell, present='none'), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                (root / 'usr-lib').mkdir()
                script = (f'say() {{ :; }}; BOARD=smartpros; RUN={root}/run; P={root}/app; FW={root}/fw\n'
                          + start_block('MALI_LIB=', "# The Smart Pro's display") + 'echo "$BASE_LD"\n')
                self.make_boot_files(root)
                env = dict(os.environ, BRICK_GPU_DEVFREQ=str(root / 'gpu'), BRICK_USR_LIB=str(root / 'usr-lib'), BRICK_DRM_DSI=str(root / 'no-dsi'))
                out = subprocess.check_output(shell + ['-c', script], env=env, text=True).strip()
                self.assertEqual(out, f'{root}/app/lib:{root}/fw/lib')
                self.assertFalse((root / 'run/lib').exists())

    def test_start_logs_smartpros_alsa_switches_and_bounds_stalled_amixer(self):
        block = start_block('vol_rc=0', '# Brick and Brick Pro share')
        for shell in shells():
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root, env, vol, _, _ = self.a523_fixture(d)
                self.make_boot_files(root)
                (root / 'headphones').write_text('0\n')
                vol(shell, 'restore')
                script = (
                    'say() { echo "$*" >>"$LOG"; }\n'
                    'brick_limit() { shift; "$@"; }\n'
                    f'BOARD=smartpros; P={root}/app; LOG={root}/boot.log; VOLUMEPID=\n'
                    + block
                )
                subprocess.run(shell + ['-c', script], env=env, check=True, timeout=10)
                log = (root / 'boot.log').read_text()
                self.assertIn('Smart Pro S: ALSA restore exit=0', log)
                self.assertIn('DAC=44 SPK=on HPOUT=on LINEOUTL=on LINEOUTR=on Swap=Off Gain=23 speaker_mute=0 headphones=0', log)

                # If amixer times out (exit 124 from brick_limit), the diagnostic logs cleanly without hanging.
                (root / 'boot.log').unlink()
                timeout_script = (
                    'say() { echo "$*" >>"$LOG"; }\n'
                    'brick_limit() { return 124; }\n'
                    f'BOARD=smartpros; P={root}/app; LOG={root}/boot.log; VOLUMEPID=\n'
                    + block
                )
                subprocess.run(shell + ['-c', timeout_script], env=env, check=True, timeout=5)
                self.assertIn('amixer readback timed out', (root / 'boot.log').read_text())


if __name__ == '__main__':
    unittest.main()
