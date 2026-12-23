#!/usr/bin/env python3
"""Host-only Brick Pro identity and inputd suspend regression tests; synthetic roots, no hardware."""
import os
from pathlib import Path
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parent.parent


class BrickPro(unittest.TestCase):
    def test_card_prefers_brickpro_identity_over_the_shared_screen(self):
        text = (ROOT / 'deploy/brick/start.sh').read_text()
        start = text.index('board() {')
        functions = text[start:text.index('\nBOARD=', start)]
        for shell in (['dash'], ['busybox', 'ash']):
            for model, dt, main, i2c, want in [
                ('', '', 'Trimui Brick Pro', False, 'brickpro'),
                ('', '', 'Trimui Brick', True, 'brickpro'),
                ('TG4040', '', '', False, 'brickpro'),
                ('', 'trimui,brick-pro\0allwinner,sun50iw10p1\0', '', False, 'brickpro'),
                ('TG3040', 'allwinner,sun50iw10p1', 'Trimui Brick', False, 'brick'),
            ]:
                with self.subTest(shell=shell, model=model, dt=dt, main=main, i2c=i2c), tempfile.TemporaryDirectory() as d:
                    root = Path(d)
                    (root / 'bin').mkdir()
                    for name, content in [('virtual_size', '1024,16384'), ('model', model), ('compatible', dt), ('bin/MainUI', main)]:
                        (root / name).write_text(content)
                    if i2c:
                        (root / 'i2c-3').touch()
                    env = dict(os.environ, FBSYS=d, FW=d, BRICK_MODEL_FILE=str(root/'model'),
                               BRICK_DT=d, BRICK_CPUINFO=str(root/'missing'), BRICK_I2C3=str(root/'i2c-3'))
                    out = subprocess.check_output(shell + ['-c', functions + '\nboard'], env=env, text=True)
                    self.assertEqual(out.strip(), want)

    def suspend_fixture(self, shell, outcome='success'):
        # Share the new dispatcher's harmless kernel capability/counter fixtures.
        import runpy
        fixture = runpy.run_path(str(ROOT/'scripts/test-brick-suspend.py'))['Suspend'].fixture
        root, env, run = fixture(self, shell, outcome)
        env['BRICK_INPUTD_SUSPEND'] = str(root/'system_suspend')
        return root, env, run

    def test_inputd_is_paused_at_kernel_entry_and_resumed_before_services(self):
        for shell in (['dash'], ['busybox', 'ash']):
            for failed in (False, True):
                with self.subTest(shell=shell, failed=failed):
                    root, env, run = self.suspend_fixture(shell)
                    marker=Path(env['BRICK_INPUTD_SUSPEND'])
                    stats=root/'sys/kernel/debug/suspend_stats'
                    Path(env['BRICK_SUSPEND_ENTER']).write_text(
                        '#!/bin/sh\n' + f'test -e "{marker}" || exit 8\necho entered >"{root}/entered"\n' +
                        ('exit 1\n' if failed else f'echo "success: 1" >"{stats}"\n'))
                    Path(env['BRICK_WPA_INIT']).write_text(
                        '#!/bin/sh\nif [ "$1" = start ]; then test ! -e "$BRICK_INPUTD_SUSPEND" || exit 8; echo resumed >"'+str(root)+'/resumed"; fi\n')
                    result=run()
                    self.assertEqual(result.returncode, 1 if failed else 0, result.stderr)
                    self.assertTrue((root/'entered').exists(), 'inputd must already be paused at kernel entry')
                    self.assertFalse(marker.exists(), 'input left paused after suspend returned/refused')
                    self.assertTrue((root/'resumed').exists(), 'input must resume before network services')

    def test_pro_poweroff_uses_its_own_zones_and_leaves_the_brick_raw_frame_alone(self):
        for shell in (['dash'], ['busybox', 'ash']):
            with self.subTest(shell=shell), tempfile.TemporaryDirectory() as d:
                root = Path(d)
                (root/'frame_hex').write_text('original-pro-frame')
                for scale in ['max_scale_lr', 'max_scale_f1f2', 'max_scale_rear']:
                    (root/scale).write_text('40\n')
                for zone in ['l', 'r', 'f1', 'f2', 'm', 'lr', 'rear']:
                    (root/f'effect_{zone}').write_text('4\n')
                (root/'effect_l').unlink()
                env = dict(os.environ, POCKETUI_DEVICE='brickpro', BRICK_LED_ANIM=d, BRICK_POWEROFF='/bin/true', BRICK_SYNC='/bin/true')
                subprocess.run(shell + [str(ROOT/'deploy/brick/hwroot/usr/bin/systemctl'), 'poweroff'], env=env, check=True, timeout=5)
                for zone in ['r','f1','f2','m','lr','rear']:
                    self.assertEqual((root/f'effect_{zone}').read_text().strip(), '0')
                for scale in ['max_scale', 'max_scale_lr', 'max_scale_f1f2', 'max_scale_rear']:
                    self.assertEqual((root/scale).read_text().strip(), '0', f'{scale}: every brightness file dark')
                self.assertFalse((root/'effect_l').exists())
                self.assertEqual((root/'frame_hex').read_text(), 'original-pro-frame')

    def test_card_start_puts_every_pro_light_out(self):
        # Reddit, 03.12.2026: a Brick Pro's stick rings stayed white and its F keys green; start.sh zeroed only max_scale (its top
        # bar). Every zone's effect and every brightness file goes to 0 on the Pro boards; the Brick keeps its own path (pocket-ui
        # writes its choice, start.sh the 23-LED raw picture), and no board gets a file its driver lacks.
        text = (ROOT / 'deploy/brick/start.sh').read_text()
        start = text.index('LA=${BRICK_LED_ANIM')
        block = text[start:text.index('# --- 4.', start)]
        pro = {'effect_enable': '1', 'anim_frames_enable': '1', 'frame_hex': 'pro-frame',
               **{f'effect_{z}': '4' for z in ['l', 'r', 'lr', 'm', 'f1', 'f2', 'rear']},
               'max_scale': '14', 'max_scale_lr': '60', 'max_scale_f1f2': '60', 'max_scale_rear': '40'}
        smart = {'effect_enable': '1', 'anim_frames_enable': '0', 'max_scale': '30', **{f'effect_{z}': '4' for z in ['l', 'r', 'm']}}
        brick = {'effect_enable': '1', 'anim_frames_enable': '1', 'max_scale': '14', 'max_scale_lr': '60', 'frame_hex': '373737 ',
                 **{f'effect_{z}': '4' for z in ['l', 'r', 'lr', 'm', 'f1', 'f2']}}
        for shell in (['dash'], ['busybox', 'ash']):
            for board, files in [('brickpro', pro), ('smartpro', smart), ('brick', brick)]:
                with self.subTest(shell=shell, board=board), tempfile.TemporaryDirectory() as d:
                    root = Path(d)
                    for name, value in files.items():
                        (root / name).write_text(value + '\n')
                    env = dict(os.environ, BOARD=board, BRICK_LED_ANIM=d)
                    subprocess.run(shell + ['-c', f'BOARD={board}\n' + block + '\ntrue'], env=env, check=True, timeout=5)
                    now = {p.name: p.read_text().strip() for p in root.iterdir()}
                    self.assertEqual(sorted(now), sorted(files), 'no file the driver lacks')
                    self.assertEqual(now['effect_enable'], '0')
                    if board == 'brick':
                        self.assertEqual(now['effect_lr'], '4', 'the Brick: pocket-ui writes its own choice')
                        self.assertEqual(now['max_scale_lr'], '60')
                        self.assertEqual(now['frame_hex'].split(), ['000000'] * 23)
                        continue
                    lit = {n: v for n, v in now.items() if (n.startswith('effect_') or n.startswith('max_scale')) and v != '0'}
                    self.assertEqual(lit, {}, f'{board}: still lit')
                    if board == 'brickpro':
                        self.assertEqual(now['frame_hex'], 'pro-frame', 'its raw picture (LED count unknown) is left alone')
            for board in ['brick', 'brickpro', 'smartpro']:
                with self.subTest(shell=shell, board=board, driver='missing'), tempfile.TemporaryDirectory() as d:
                    env = dict(os.environ, BRICK_LED_ANIM=str(Path(d)/'missing'))
                    out = subprocess.run(shell + ['-c', f'BOARD={board}\n' + block + '\necho done'], env=env, capture_output=True, text=True, timeout=5)
                    self.assertEqual((out.stdout.strip(), out.stderr.strip()), ('done', ''), 'no driver: nothing written, nothing said')

    def test_marker_failure_refuses_kernel_entry(self):
        for shell in (['dash'], ['busybox', 'ash']):
            with self.subTest(shell=shell):
                root, env, run = self.suspend_fixture(shell)
                env['BRICK_INPUTD_SUSPEND'] = str(root/'missing/system_suspend')
                out=run()
                self.assertNotEqual(out.returncode, 0)
                self.assertNotIn('enter', (root/'calls').read_text() if (root/'calls').exists() else '',
                                 'must refuse sleep when inputd cannot be paused')

    def test_interrupted_suspend_releases_inputd(self):
        import signal
        for shell in (['dash'], ['busybox', 'ash']):
            with self.subTest(shell=shell):
                root, env, _ = self.suspend_fixture(shell)
                marker=Path(env['BRICK_INPUTD_SUSPEND'])
                Path(env['BRICK_UBUS']).write_text('#!/bin/sh\ntouch "'+str(root)+'/reached"\nexec sleep 20\n')
                proc = subprocess.Popen(shell + [str(ROOT/'deploy/brick/hwroot/usr/bin/systemctl'), 'suspend'], env=env,
                                        start_new_session=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                try:
                    deadline = time.monotonic() + 5
                    while not (root/'reached').exists() and time.monotonic() < deadline:
                        time.sleep(0.01)
                    self.assertTrue((root/'reached').exists(), 'interruption must exercise the paused network helper')
                    self.assertTrue(marker.exists())
                    os.killpg(proc.pid, signal.SIGTERM)
                    self.assertNotEqual(proc.wait(timeout=5), 0)
                    self.assertFalse(marker.exists(), 'input must not remain paused after termination')
                    deadline=time.monotonic()+5
                    while (root/'tmp/brick-suspend.lock').exists() and time.monotonic()<deadline:
                        time.sleep(.01)
                finally:
                    if proc.poll() is None:
                        os.killpg(proc.pid, signal.SIGKILL)
                        proc.wait(timeout=5)

    def test_brickpro_enables_gpio243_slider_while_smartpro_keeps_it_disabled(self):
        text = (ROOT / 'deploy/brick/start.sh').read_text()
        slider_gate = text[text.index('case "$BOARD" in brick|brickpro'):text.index('# Overlap mixer setup')]
        watch_gate = text[text.index('# Brick and Brick Pro share'):text.index('[ -z "$SSHSTOPPID" ]')]
        for shell in (['dash'], ['busybox', 'ash']):
            for board, want_disabled, want_watch in [
                ('brick', '', 'yes'),
                ('brickpro', '', 'yes'),
                ('smartpro', '1', 'no'),
            ]:
                with self.subTest(shell=shell, board=board), tempfile.TemporaryDirectory() as d:
                    root = Path(d)
                    (root / 'bin').mkdir()
                    hw = root / 'bin/brick-hw'
                    hw.write_text(f'#!/bin/sh\necho "$1" >"{root}/watched"\n')
                    hw.chmod(0o755)
                    script = (
                        f'BOARD={board}; P="{root}"; LOG="{root}/log"; unset BRICK_NO_SLIDER\n'
                        + slider_gate + '\n'
                        + watch_gate + '\n'
                        + 'wait\n'
                        + 'printf "%s|%s\\n" "${BRICK_NO_SLIDER:-}" "$([ -e "$P/watched" ] && echo yes || echo no)"\n'
                    )
                    out = subprocess.check_output(shell + ['-c', script], text=True, timeout=5)
                    self.assertEqual(out.strip(), f'{want_disabled}|{want_watch}')


if __name__ == '__main__':
    unittest.main()
