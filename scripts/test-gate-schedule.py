#!/usr/bin/env python3
"""Exercise lane ordering/failures with bounded processes; no compilation/device access."""
import importlib.util
import os
import signal
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT=Path(__file__).resolve().parent.parent
spec=importlib.util.spec_from_file_location("gate_cpus", ROOT/"scripts/gate-cpus.py")
cpu=importlib.util.module_from_spec(spec)
spec.loader.exec_module(cpu)
siblings={n:{n%8,n%8+8} for n in range(16)}
checks=0

def check(ok, message):
    global checks
    if not ok: raise AssertionError(message)
    checks+=1

# Exhaustive caps in this small topology: no CPU or SMT sibling can cross lanes.
for mask in range(1,1<<16):
    allowed={n for n in range(16) if mask & (1<<n)}
    p=cpu.plan(allowed,siblings,True,True,True)
    lanes=[p[k] for k in ("normal","launcher","small")]
    assert set.union(*lanes)==allowed
    for i,a in enumerate(lanes):
        for b in lanes[i+1:]:
            assert not(a&b)
            assert all(not(siblings[n]&b) for n in a)
check(True,"every cap keeps whole SMT groups and exactly the allowed CPUs")
for exclusive,enabled,taskset in [(False,True,True),(True,False,True),(True,True,False)]:
    check(not cpu.plan(set(range(16)),siblings,exclusive,enabled,taskset)["parallel"],"shared/disabled/no-taskset fallback")
check(not cpu.plan(set(range(16)),{0:{0}},True,True,True)["parallel"],"unknown topology stays serial")
for value in ["", "1-0", "-1", "1,,2", "1;echo", "0-999999999"]:
    try: cpu.cpus(value)
    except ValueError: check(True,"invalid cap rejected")
    else: raise AssertionError(value)
try: cpu.plan(set(),siblings,True,True,True)
except ValueError: check(True,"empty intersection rejected")
else: raise AssertionError("empty cap accepted")
check(cpu.cpus("0-2,8")=={0,1,2,8},"taskset syntax parsed")
bad_env=dict(os.environ,GATE_CPUSET="not-a-list")
bad=subprocess.run([sys.executable,str(ROOT/"scripts/gate-cpus.py")],env=bad_env,text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
check(bad.returncode!=0 and "CPU allocation FAILED" in bad.stdout,"CLI rejects invalid cap before heavy work")

with tempfile.TemporaryDirectory(prefix="gate-schedule-") as tmp:
    root=Path(tmp); tree=root/"tree"; bins=root/"bin"; logs=root/"logs"; events=root/"events"
    for d in (tree/"scripts",bins,logs,events):d.mkdir(parents=True,exist_ok=True)
    def put(path,text):
        path.parent.mkdir(parents=True,exist_ok=True);path.write_text(text);path.chmod(0o755)
    for name in ("gate.sh","gate-shell.sh","check-compile.sh"):
        text=(ROOT/"scripts"/name).read_text().replace("/tmp/gate-",str(logs/"gate-"))
        if name=="gate.sh": text=text.replace("export PATH=$HOME/.cargo/bin:$HOME/opt/zig:$PATH",'export PATH="$FIXTURE_BIN:$PATH"')
        put(tree/"scripts"/name,text)
    put(tree/"scripts/gate-cpus.py",'''import os
parallel=os.environ.get("GATE_EXCLUSIVE")=="1" and os.environ.get("GATE_PARALLEL")!="0"
print("gate_allowed='0,1,2,3,4,5,6,7' gate_normal='0,1,2,3,4,5' gate_launcher='6' gate_small='7' gate_cores='6' gate_parallel='%d'"%parallel)
''')
    put(tree/".config/nextest.toml","[profile.default]\ntest-threads = 4\n")
    put(bins/"taskset",'''#!/bin/sh
if [ "$1" = -pc ]; then exit 0; fi
[ "$1" = -c ] || exit 2
export FIXTURE_CPUS=$2
shift 2
exec "$@"
''')
    # The first command of each lane rendezvous with Rust, proving real overlap.
    stage='''#!/usr/bin/env python3
import os,pathlib,time,sys
root=pathlib.Path(os.environ['FIXTURE_EVENTS']);kind=sys.argv[1]
if os.environ.get('GATE_EXCLUSIVE')=='1' and not(root/'build').exists():sys.exit('lane started before compilation')
# Whole files only (a temporary file, then a rename): the test polls them while this writes.
def put(name,text):
 tmp=root/(name+'.tmp');tmp.write_text(text);os.replace(tmp,root/name)
put(kind+'.start',os.environ.get('FIXTURE_CPUS','all'))
put(kind+'.pid',str(os.getpid()))
if os.environ.get('FIXTURE_BLOCK')=='1':time.sleep(120)
if os.environ.get('FIXTURE_OVERLAP')=='1':
 peers=['rust','launcher','small']
 if os.environ.get('GATE_BRICK_PARALLEL')=='1':peers.append('brick')
 until=time.monotonic()+5
 while not all((root/(s+'.start')).exists() for s in peers):
  if time.monotonic()>until:sys.exit('lanes never overlapped: '+','.join(peers))
  time.sleep(.005)
if kind=='rust' and os.environ.get('FIXTURE_SLOW_RUST'):time.sleep(float(os.environ['FIXTURE_SLOW_RUST']))
if kind=='small' and os.environ.get('FIXTURE_KILL')=='1':
 os.kill(os.getppid(),9)
 time.sleep(.02)
if kind=='small' and os.environ.get('GATE_EXCLUSIVE')=='1':time.sleep(.05)
(root/(kind+'.end')).touch()
if kind==os.environ.get('FIXTURE_FAIL'):sys.exit(1)
'''
    put(bins/"stage",stage)
    put(bins/"cargo",'''#!/bin/sh
case " $* " in
 *"nextest --version"*) echo "cargo-nextest 0.9.99"; exit 0 ;;
 *" nextest list "*|*" --test button_layout -q -- --list "*)
  # The gate asks for the Brick's controllers and slider by name before it runs them: every name it wants is there.
  for n in $(sed -n '/^brick_corpus_names="/,/"$/p' scripts/gate.sh | sed 's/^brick_corpus_names=//' | tr -d '"'); do echo "input_corpus_tests::$n: test"; done
  echo "brick_hw::tests::the_saved_slider_choice_reaches_the_card_watcher: test"; exit 0 ;;
 *"nextest run "*)
  # Brick nextest runs in brick_stage (has --features brick): record brick env/cache and stage brick, not rust!
  case " $* " in
   *" --features brick "*)
    printf '%s|%s|%s|%s\n' "${CARGO_TARGET_DIR:-}" "${CARGO_BUILD_JOBS:-}" "${NEXTEST_TEST_THREADS:-}" "${POCKETUI_SNAPSHOT_CACHE_DIR:-}" >>"$FIXTURE_EVENTS/brick.envs"
    if [ ! -f "$FIXTURE_EVENTS/brick.env" ]; then
     printf '%s|%s|%s|%s\n' "${CARGO_TARGET_DIR:-}" "${CARGO_BUILD_JOBS:-}" "${NEXTEST_TEST_THREADS:-}" "${POCKETUI_SNAPSHOT_CACHE_DIR:-}" >"$FIXTURE_EVENTS/brick.env"
    fi
    if [ -f "$FIXTURE_EVENTS/rust.end" ]; then
     echo "after-rust" >"$FIXTURE_EVENTS/brick-nextest.order"
    else
     echo "before-rust" >"$FIXTURE_EVENTS/brick-nextest.order"
    fi
    if [ "$GATE_EXCLUSIVE" = 1 ] && [ "${GATE_BRICK_PARALLEL:-0}" = 1 ] && [ ! -f "$FIXTURE_EVENTS/brick.start" ]; then
     stage brick || exit $?
    fi
    [ "$FIXTURE_FAIL" != "brick-run" ] || exit 1
    touch "$FIXTURE_EVENTS/brick"
    echo '     Summary [   0.200s] 7 tests run: 7 passed, 0 skipped'
    exit 0 ;;
  esac
  # cargo-nextest writes junit.xml under the workspace's target/nextest/default/ even when CARGO_TARGET_DIR is elsewhere.
  printf '%s\n' "$*" >>"$FIXTURE_EVENTS/nextest.args"
  jdir="$PWD/target/nextest/default"
  mkdir -p "$jdir"
  {
   echo '<?xml version="1.0" encoding="UTF-8"?>'
   echo '<testsuites name="nextest-run">'
   echo '  <testsuite name="pocket-ui::slow_suite">'
   i=1
   while [ "$i" -le 25 ]; do
    printf '    <testcase name="case_%02d" classname="pocket-ui::slow_suite" time="%d.500"/>\n' "$i" "$i"
    i=$((i + 1))
   done
   echo '  </testsuite>'
   echo '</testsuites>'
  } >"$jdir/junit.xml"
  stage rust || exit $?
  if [ "${FIXTURE_NEXTEST_EMPTY:-0}" = 1 ]; then
   echo '     Summary [   0.001s] 0 tests run: 0 passed, 25 skipped'
  else
   echo '     Summary [   1.000s] 25 tests run: 25 passed, 0 skipped'
  fi
  exit 0 ;;
 *"check "*)
  stage=linux
  case " $* " in *" --features brick "*) stage=brick ;; esac
  touch "$FIXTURE_EVENTS/check-$stage"
  if [ "$stage" = brick ] && [ "${FIXTURE_COMPILE_OVERLAP:-0}" = 1 ]; then
   i=0
   while [ ! -f "$FIXTURE_EVENTS/check-android" ] && [ "$i" -lt 200 ]; do sleep 0.01; i=$((i+1)); done
   [ -f "$FIXTURE_EVENTS/check-android" ] || { echo "brick check did not overlap android check"; exit 1; }
  fi
  [ "$FIXTURE_FAIL" != "$stage" ] || exit 1
  touch "$FIXTURE_EVENTS/check-$stage.done"
  echo "compile check"; exit 0 ;;
 *" --no-run "*)
  case " $* " in
   *" --features brick "*)
    printf '%s|%s|%s|%s\n' "${CARGO_TARGET_DIR:-}" "${CARGO_BUILD_JOBS:-}" "${RUST_TEST_THREADS:-}" "${POCKETUI_SNAPSHOT_CACHE_DIR:-}" >>"$FIXTURE_EVENTS/brick.envs"
    if [ ! -f "$FIXTURE_EVENTS/brick.env" ]; then
     printf '%s|%s|%s|%s\n' "${CARGO_TARGET_DIR:-}" "${CARGO_BUILD_JOBS:-}" "${RUST_TEST_THREADS:-}" "${POCKETUI_SNAPSHOT_CACHE_DIR:-}" >"$FIXTURE_EVENTS/brick.env"
    fi
    if [ "$GATE_EXCLUSIVE" = 1 ] && [ "${GATE_BRICK_PARALLEL:-0}" = 1 ] && [ ! -f "$FIXTURE_EVENTS/brick.start" ]; then
     stage brick || exit $?
    fi
    if [ "${FIXTURE_BRICK_WAIT_RUNNER:-0}" = 1 ]; then
     sleep 0.15
    fi
    exit 0 ;;
  esac
  touch "$FIXTURE_EVENTS/build"; exit 0 ;;
 *" --features brick "*)
  printf '%s|%s|%s|%s\n' "${CARGO_TARGET_DIR:-}" "${CARGO_BUILD_JOBS:-}" "${RUST_TEST_THREADS:-}" "${POCKETUI_SNAPSHOT_CACHE_DIR:-}" >>"$FIXTURE_EVENTS/brick.envs"
  if [ ! -f "$FIXTURE_EVENTS/brick.env" ]; then
   printf '%s|%s|%s|%s\n' "${CARGO_TARGET_DIR:-}" "${CARGO_BUILD_JOBS:-}" "${RUST_TEST_THREADS:-}" "${POCKETUI_SNAPSHOT_CACHE_DIR:-}" >"$FIXTURE_EVENTS/brick.env"
  fi
  if [ "$GATE_EXCLUSIVE" = 1 ] && [ "${GATE_BRICK_PARALLEL:-0}" = 1 ]; then
   if [ ! -f "$FIXTURE_EVENTS/brick.start" ]; then
    stage brick || exit $?
   fi
  elif [ "$GATE_EXCLUSIVE" = 1 ]; then
   for lane in rust launcher small; do [ -f "$FIXTURE_EVENTS/$lane.end" ] || exit 1; done
  fi
  [ "$FIXTURE_FAIL" != "brick-run" ] || exit 1
  touch "$FIXTURE_EVENTS/brick"; echo 'test result: ok. 1 passed'; exit 0 ;;
 *" --doc "*) echo 'test result: ok. 1 passed'; exit 0 ;;
 *) stage rust || exit $? ;;
esac
echo 'test result: ok. 1 passed'
''')
    put(tree/"scripts/check-platforms.sh",'''#!/bin/sh
for part in "$@"; do
 printf '%s\n' "${GATE_ANDROID_TARGET_DIR:-}" >"$FIXTURE_EVENTS/check-$part.tdir"
 if [ -f "$FIXTURE_EVENTS/check-brick.done" ]; then
  echo "after-brick" >"$FIXTURE_EVENTS/check-$part.order"
 else
  echo "during-brick" >"$FIXTURE_EVENTS/check-$part.order"
 fi
 touch "$FIXTURE_EVENTS/check-$part"
 if [ "${FIXTURE_COMPILE_OVERLAP:-0}" = 1 ]; then
  i=0
  while [ ! -f "$FIXTURE_EVENTS/check-brick" ] && [ "$i" -lt 200 ]; do sleep 0.01; i=$((i+1)); done
  [ -f "$FIXTURE_EVENTS/check-brick" ] || { echo "android check did not overlap brick check"; exit 1; }
 fi
 [ "$FIXTURE_FAIL" != "$part" ] || exit 1
done
echo "check-platforms: $* ok (0 s)"
''')
    put(tree/"scripts/test-timing.sh",'''#!/bin/sh
for lane in rust launcher small; do
 if [ "$GATE_EXCLUSIVE" = 1 ]; then [ -f "$FIXTURE_EVENTS/$lane.end" ] || exit 1; fi
done
if [ "$GATE_EXCLUSIVE" = 1 ] && [ "${GATE_BRICK_PARALLEL:-0}" = 1 ]; then
 [ -f "$FIXTURE_EVENTS/brick.end" ] || exit 1
fi
touch "$FIXTURE_EVENTS/timing"
echo 'test result: ok. 1 passed'
''')
    for suite in ['deploy/test-run-pocket-ui.sh','scripts/test-verify-device.sh','scripts/test-check-core-licences.sh','deploy/package/test-package.sh','deploy/test-grub-quiet.sh','scripts/image/test-grub-checks.sh','scripts/image/test-bios-checks.sh','scripts/test-check-release-tree.sh','scripts/image/test-rocknix-source.sh','scripts/image/test-h700-pins.sh','scripts/image/test-storage-budget.sh','deploy/fat/test-hook.sh','deploy/image/test-mount-storage.sh','scripts/image/test-first-boot-sim.sh','deploy/darkos/test-make-port.sh']:
        kind='launcher' if 'test-run-pocket-ui' in suite else 'small' if 'verify-device' in suite else ''
        put(tree/suite, '#!/bin/sh\n'+(f'exec stage {kind}\n' if kind else 'exit 0\n'))
    for script in ['scripts/test-device-portability.py','scripts/test-device-transfer.py','scripts/image/test-receipts.py','scripts/android/test-release-check.py','scripts/test-package-complete.py']: put(tree/script,'pass\n')
    put(tree/'scripts/gate-select.py','import sys\nprint("gate-paperplane: ok (2 passed)" if "--run-paperplane" in sys.argv else "full")\n')
    put(tree/'scripts/test-paperplane.py','pass\n')
    (tree/"src").mkdir(); (tree/"tests").mkdir()
    (tree/"tests/button_layout.rs").touch()
    (tree/"Cargo.toml").write_text("[features]\nbrick = []\n")
    (tree/"android/player").mkdir(parents=True)
    (tree/"android/player/Cargo.toml").touch()
    for suite in ["brick_settings_walk","text_size","long_titles","search_titles","nav_explorer"]:(tree/f"tests/{suite}.rs").touch()
    (tree/".gate-changed").write_text("src/player.rs\n")
    default_target=root/"target-main"
    env={k:v for k,v in os.environ.items() if not k.startswith(('GATE_','POCKETUI_SNAPSHOT_CACHE'))}
    env.update(FIXTURE_BIN=str(bins),FIXTURE_EVENTS=str(events),GATE_RUNNER='cargo',GATE_BRICK_PARALLEL='1',CARGO_TARGET_DIR=str(default_target),TMPDIR=str(root))
    def run(label,exclusive='1',overlap='1',fail='',kill='0',extra=None):
        for p in events.iterdir():p.unlink()
        current=dict(env,GATE_EXCLUSIVE=exclusive,FIXTURE_OVERLAP=overlap,FIXTURE_FAIL=fail,FIXTURE_KILL=kill)
        if extra: current.update(extra)
        out=subprocess.run(['sh',str(tree/'scripts/gate.sh'),str(tree)],env=current,text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,timeout=20)
        (logs/f'{label}.log').write_text(out.stdout)
        return out
    for part in ('linux','brick','android'):
        out=run('compile-red-'+part,fail=part)
        check(out.returncode==1 and 'compile-first FAILED' in out.stdout,out.stdout)
        check((events/('check-'+part)).exists(),'selected compiler ran')
        check(not(events/'build').exists(),'compile error stops before test codegen')
        check(not any((events/(lane+'.start')).exists() for lane in ('rust','launcher','small','brick')),'compile error starts no lane')
    out=run('parallel')
    check(out.returncode==0,out.stdout)
    check((events/'build').exists(),"precompile before lanes")
    check((events/'timing').exists(),"timing follows complete lanes including Brick")
    check((events/'brick').exists(),"parallel Brick ran")
    check([(events/f'{lane}.start').read_text() for lane in ('rust','launcher','small','brick')]==['0,1,2,3,4,5','6','7','0,1,2,3,4,5'],"lane affinity including Brick")
    btarget, bjobs, bthreads, bcache = (events/'brick.env').read_text().strip().split('|')
    check(btarget == str(default_target) + '-brick', f'parallel Brick isolated target: {btarget}')
    check(int(bjobs) <= 2 and int(bthreads) <= 2, f'parallel Brick bounded concurrency before runner.done: jobs={bjobs} threads={bthreads}')
    check(bcache.endswith('/snapshots-brick'), f'parallel Brick isolated snapshot cache: {bcache}')
    check('GATE: ok' in out.stdout,"parallel success")
    # Dynamic post-runner unthrottling + nextest in brick_stage: jobs=2 while runner runs, unthrottled (6) after runner.done.
    out=run('brick-unthrottle',extra={'GATE_RUNNER':'nextest','FIXTURE_BRICK_WAIT_RUNNER':'1'})
    check(out.returncode==0,out.stdout)
    benvs=[line.split('|') for line in (events/'brick.envs').read_text().strip().splitlines()]
    check(len(benvs) >= 2 and int(benvs[0][1]) <= 2 and int(benvs[-1][2]) == 6 and all(row[3].endswith('/snapshots-brick') for row in benvs),
          f'Brick unthrottles after runner.done with snapshots-brick cache: {benvs}')
    # Even when --no-run finishes well BEFORE runner finishes, brick nextest MUST wait for runner.done and launch unthrottled!
    out=run('brick-wait-runner-done',extra={'GATE_RUNNER':'nextest','FIXTURE_SLOW_RUST':'0.25','FIXTURE_BRICK_WAIT_RUNNER':'0'})
    check(out.returncode==0,out.stdout)
    benvs=[line.split('|') for line in (events/'brick.envs').read_text().strip().splitlines()]
    check((events/'brick-nextest.order').read_text().strip() == 'after-rust',
          f'brick nextest started before runner finished: {(events/"brick-nextest.order").read_text()}')
    check(len(benvs) >= 2 and int(benvs[0][1]) <= 2 and int(benvs[-1][2]) == 6,
          f'brick nextest did not unthrottle to 6 threads after runner.done: {benvs}')
    # Unthrottled threads cap respects GATE_TEST_THREADS (e.g. 4 on a 4-thread host).
    out=run('brick-unthrottle-cap',extra={'GATE_RUNNER':'nextest','GATE_TEST_THREADS':'4','CARGO_BUILD_JOBS':'4','FIXTURE_SLOW_RUST':'0.15'})
    check(out.returncode==0,out.stdout)
    benvs=[line.split('|') for line in (events/'brick.envs').read_text().strip().splitlines()]
    check(len(benvs) >= 2 and int(benvs[-1][2]) == 4, f'brick unthrottled threads must respect GATE_TEST_THREADS=4: {benvs}')
    # GATE_FAIL_FAST=1 red runner cancels waiting brick_stage before brick nextest ever launches.
    out=run('brick-fail-fast-no-nextest',fail='rust',extra={'GATE_RUNNER':'nextest','GATE_FAIL_FAST':'1','FIXTURE_SLOW_RUST':'0.15'})
    check(out.returncode==1 and 'gate: fail-fast: nextest failed' in out.stdout and not (events/'brick').exists(),
          f'fail-fast red runner must not launch brick nextest: rc={out.returncode} {out.stdout}')
    # Parallel check-compile.sh: brick --all-targets overlaps check-platforms.sh android with isolated android target dir,
    # while GATE_COMPILE_PARALLEL=0 stays strictly serial.
    out=run('compile-parallel-overlap',exclusive='0',overlap='0',extra={'GATE_COMPILE_PARALLEL':'1','FIXTURE_COMPILE_OVERLAP':'1','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==0 and 'brick --all-targets (parallel with platforms)' in out.stdout and 'check-platforms: android ok' in out.stdout,out.stdout)
    check((events/'check-android.tdir').read_text().strip() == str(default_target) + '-android',
          f'android target dir not isolated: {(events/"check-android.tdir").read_text()}')
    out=run('compile-serial-order',exclusive='0',overlap='0',extra={'GATE_COMPILE_PARALLEL':'0','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==0 and (events/'check-android.order').read_text().strip() == 'after-brick',
          f'GATE_COMPILE_PARALLEL=0 did not serialize android after brick: {out.stdout}')
    # Parallel post-runner lanes (JVM || i18n_snapshots || text_lane || nav_android): true overlap + strict red propagation!
    put(tree/'scripts/gate-parts.py','''print("tier=fast heavy='' skip='' nightly_tests='' brick_full=0 brick_text=0 i18n_matrix=1 android=1 android_skip='' shell_tests=0 why_shell='' text_lane=1 why_text='fixture' text_suites='text_size' text_tests='text_case_a' nav_android=1 why_nav='fixture' nav_test='nav_case_a'")
''')
    (tree/'tests/i18n_snapshots.rs').touch()
    companion_post=tree/'scripts/android/test/file-reader-rule.sh'
    put(companion_post,'''#!/bin/sh
[ "$1" = --if-available ] || exit 2
touch "$FIXTURE_EVENTS/post-jvm.start"
if [ "${FIXTURE_POST_OVERLAP:-0}" = 1 ]; then
 i=0
 while { [ ! -f "$FIXTURE_EVENTS/post-i18n.start" ] || [ ! -f "$FIXTURE_EVENTS/post-text.start" ] || [ ! -f "$FIXTURE_EVENTS/post-nav.start" ]; } && [ "$i" -lt 250 ]; do
  sleep 0.01; i=$((i+1))
 done
 [ -f "$FIXTURE_EVENTS/post-i18n.start" ] && [ -f "$FIXTURE_EVENTS/post-text.start" ] && [ -f "$FIXTURE_EVENTS/post-nav.start" ] || { echo "jvm did not overlap post lanes"; exit 1; }
fi
touch "$FIXTURE_EVENTS/post-jvm.done"
[ "${FIXTURE_POST_FAIL:-}" != "jvm" ] || exit 1
exit 0
''')
    saved_cargo_post=(bins/'cargo').read_text()
    post_cargo_hook=''' *" --test i18n_snapshots "*)
  touch "$FIXTURE_EVENTS/post-i18n.start"
  if [ "${FIXTURE_POST_OVERLAP:-0}" = 1 ]; then
   i=0
   while { [ ! -f "$FIXTURE_EVENTS/post-jvm.start" ] || [ ! -f "$FIXTURE_EVENTS/post-text.start" ] || [ ! -f "$FIXTURE_EVENTS/post-nav.start" ]; } && [ "$i" -lt 250 ]; do sleep 0.01; i=$((i+1)); done
   [ -f "$FIXTURE_EVENTS/post-jvm.start" ] && [ -f "$FIXTURE_EVENTS/post-text.start" ] && [ -f "$FIXTURE_EVENTS/post-nav.start" ] || { echo "i18n did not overlap post lanes"; exit 1; }
  fi
  touch "$FIXTURE_EVENTS/post-i18n.done"
  [ "${FIXTURE_POST_FAIL:-}" != "i18n" ] || { echo "FAILED i18n"; exit 1; }
  echo 'test result: ok. 2 passed'; exit 0 ;;
 *" --test text_size "*" --ignored --list "*)
  echo 'text_case_a: test'; exit 0 ;;
 *" --test text_size "*" --ignored "*)
  touch "$FIXTURE_EVENTS/post-text.start"
  if [ "${FIXTURE_POST_OVERLAP:-0}" = 1 ]; then
   i=0
   while { [ ! -f "$FIXTURE_EVENTS/post-jvm.start" ] || [ ! -f "$FIXTURE_EVENTS/post-i18n.start" ] || [ ! -f "$FIXTURE_EVENTS/post-nav.start" ]; } && [ "$i" -lt 250 ]; do sleep 0.01; i=$((i+1)); done
   [ -f "$FIXTURE_EVENTS/post-jvm.start" ] && [ -f "$FIXTURE_EVENTS/post-i18n.start" ] && [ -f "$FIXTURE_EVENTS/post-nav.start" ] || { echo "text_lane did not overlap post lanes"; exit 1; }
  fi
  touch "$FIXTURE_EVENTS/post-text.done"
  [ "${FIXTURE_POST_FAIL:-}" != "text" ] || { echo "FAILED text_case_a"; exit 1; }
  echo 'test result: ok. 1 passed'; exit 0 ;;
 *" --test nav_explorer "*" --ignored --list "*)
  echo 'nav_case_a: test'; exit 0 ;;
 *" --test nav_explorer "*" --ignored "*)
  touch "$FIXTURE_EVENTS/post-nav.start"
  if [ "${FIXTURE_POST_OVERLAP:-0}" = 1 ]; then
   i=0
   while { [ ! -f "$FIXTURE_EVENTS/post-jvm.start" ] || [ ! -f "$FIXTURE_EVENTS/post-i18n.start" ] || [ ! -f "$FIXTURE_EVENTS/post-text.start" ]; } && [ "$i" -lt 250 ]; do sleep 0.01; i=$((i+1)); done
   [ -f "$FIXTURE_EVENTS/post-jvm.start" ] && [ -f "$FIXTURE_EVENTS/post-i18n.start" ] && [ -f "$FIXTURE_EVENTS/post-text.start" ] || { echo "nav_android did not overlap post lanes"; exit 1; }
  fi
  touch "$FIXTURE_EVENTS/post-nav.done"
  [ "${FIXTURE_POST_FAIL:-}" != "nav" ] || { echo "FAILED nav_case_a"; exit 1; }
  echo 'test result: ok. 1 passed'; exit 0 ;;
 *" --doc "*)'''
    put(bins/'cargo',saved_cargo_post.replace(' *" --doc "*)', post_cargo_hook))
    out=run('post-parallel-overlap',exclusive='0',overlap='0',extra={'GATE_RUNNER':'nextest','GATE_POST_PARALLEL':'1','FIXTURE_POST_OVERLAP':'1','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==0 and 'GATE: ok' in out.stdout,out.stdout)
    check(all((events/f'post-{k}.done').exists() for k in ('jvm','i18n','text','nav')),'all 4 parallel post-runner lanes executed')
    check('JVM file-reader companion passed' in out.stdout and 'gate: text lane (fixture)' in out.stdout and 'gate: Android navigation (fixture)' in out.stdout,out.stdout)
    for red_lane, marker in [('jvm','JVM file-reader companion FAILED'),('i18n','GATE: tests FAILED'),('text',', RED'),('nav',', RED')]:
        out=run('post-parallel-red-'+red_lane,exclusive='0',overlap='0',extra={'GATE_RUNNER':'nextest','GATE_POST_PARALLEL':'1','FIXTURE_POST_FAIL':red_lane,'GATE_BRICK_PARALLEL':'0'})
        check(out.returncode==1 and marker in out.stdout and 'GATE: ok' not in out.stdout,
              f'red parallel post-runner lane {red_lane} must fail gate: rc={out.returncode} {out.stdout}')
    out=run('post-serial-fallback',exclusive='0',overlap='0',extra={'GATE_RUNNER':'nextest','GATE_POST_PARALLEL':'0','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==0 and all((events/f'post-{k}.done').exists() for k in ('jvm','i18n','text','nav')),out.stdout)
    put(bins/'cargo',saved_cargo_post)
    companion_post.unlink()
    (tree/'tests/i18n_snapshots.rs').unlink()
    (tree/'scripts/gate-parts.py').unlink()
    # Explicit serial Brick fallback keeps default target and runs after lanes finish.
    out=run('brick-serial',extra={'GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==0,out.stdout)
    check((events/'brick').exists(),"serial Brick ran")
    check((events/'brick.env').read_text().strip().split('|')[0] == str(default_target), "serial Brick uses default target")
    # Parallel Brick failure must fail the gate and never permit timing.
    out=run('red-brick',fail='brick-run')
    check(out.returncode==1 and 'parallel Brick stage FAILED' in out.stdout and 'GATE: Brick tests FAILED' in out.stdout and 'GATE: ok' not in out.stdout,out.stdout)
    check(not(events/'timing').exists(),"failed Brick never permits timing")
    # Nextest run prints the Top 20 slowest tests from junit.xml in descending order.
    out=run('nextest-slowest',extra={'GATE_RUNNER':'nextest'})
    check(out.returncode==0,out.stdout)
    check('gate: slowest 20 nextest tests (of 25, 337.5s sum):' in out.stdout,out.stdout)
    check(' 1.   25.50s  pocket-ui::slow_suite case_25' in out.stdout,out.stdout)
    check('20.    6.50s  pocket-ui::slow_suite case_06' in out.stdout,out.stdout)
    check('case_05' not in out.stdout,"ranks 21..25 excluded from top 20")
    # Partitioned nextest shards (main1 + main2 + 3-way main3) and fail-closed guards.
    out=run('shard-main1',exclusive='1',overlap='0',extra={'GATE_FULL':'1','GATE_SHARD':'main1','GATE_RUNNER':'nextest','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==0,out.stdout)
    check('--partition count:1/2' in (events/'nextest.args').read_text(),"main1 passes --partition count:1/2")
    check('gate: shard main1: the Brick corpus' in out.stdout,out.stdout)
    check('gate: shard main1; nextest partition count:1/2' in out.stdout,out.stdout)
    check((events/'timing').exists() and not (events/'brick').exists(),"main1 runs timing and delegates brick")
    out=run('shard-main2',exclusive='0',overlap='0',extra={'GATE_FULL':'1','GATE_SHARD':'main2','GATE_RUNNER':'nextest','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==0,out.stdout)
    check('--partition count:2/2' in (events/'nextest.args').read_text(),"main2 passes --partition count:2/2")
    check('gate: tier full; shard main2; nextest partition count:2/2' in out.stdout,out.stdout)
    check('gate: shard main2; profile gate; nextest partition count:2/2; runner ' in out.stdout,out.stdout)
    check('GATE: ok (25 passed)' in out.stdout,out.stdout)
    check(not (events/'check-linux').exists() and not (events/'timing').exists() and not (events/'launcher.start').exists() and not (events/'brick').exists(),
          "main2 skips compile-first, shells, brick and timing")
    # 3-way partition main3 with host-budgets.txt respected identically to main1.
    (tree/'scripts/host-budgets.txt').write_text('test lib slow::budget_one\nsuite nav_explorer\n')
    out=run('shard-main3',exclusive='0',overlap='0',extra={'GATE_FULL':'1','GATE_SHARD':'main3','GATE_NEXTEST_PART':'3/3','GATE_RUNNER':'nextest','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==0,out.stdout)
    nargs=(events/'nextest.args').read_text()
    check('--partition count:3/3' in nargs and 'test(=slow::budget_one)' in nargs and '--test nav_explorer' not in nargs and '--test text_size' in nargs,
          f'main3 applies partition 3/3 and host budgets: {nargs}')
    (tree/'scripts/host-budgets.txt').unlink()
    # Partitioned shards must fail closed when runner=cargo, nextest.toml is missing, empty tests run, or args are invalid.
    for label, extra in [
        ('part-cargo-main1', {'GATE_FULL':'1','GATE_SHARD':'main1','GATE_RUNNER':'cargo'}),
        ('part-cargo-main2', {'GATE_FULL':'1','GATE_SHARD':'main2','GATE_RUNNER':'cargo'}),
        ('part-no-full', {'GATE_SHARD':'main2','GATE_RUNNER':'nextest'}),
        ('part-zero-idx', {'GATE_FULL':'1','GATE_SHARD':'main1','GATE_NEXTEST_PART':'0/2','GATE_RUNNER':'nextest'}),
        ('part-oob', {'GATE_FULL':'1','GATE_SHARD':'main2','GATE_NEXTEST_PART':'3/2','GATE_RUNNER':'nextest'}),
        ('part-one-total', {'GATE_FULL':'1','GATE_SHARD':'main1','GATE_NEXTEST_PART':'1/1','GATE_RUNNER':'nextest'}),
        ('part-mismatch', {'GATE_FULL':'1','GATE_SHARD':'main1','GATE_NEXTEST_PART':'2/2','GATE_RUNNER':'nextest'}),
        ('part-on-all', {'GATE_FULL':'1','GATE_SHARD':'all','GATE_NEXTEST_PART':'1/2','GATE_RUNNER':'nextest'}),
        ('part-on-brick', {'GATE_FULL':'1','GATE_SHARD':'brick','GATE_NEXTEST_PART':'1/2','GATE_RUNNER':'nextest'}),
        ('part-main3-no-part', {'GATE_FULL':'1','GATE_SHARD':'main3','GATE_RUNNER':'nextest'}),
    ]:
        out=run(label,exclusive='0',overlap='0',extra=extra)
        check(out.returncode==2,f'{label} must exit 2 (got {out.returncode}): {out.stdout}')
    out=run('part-empty-main2',exclusive='0',overlap='0',extra={'GATE_FULL':'1','GATE_SHARD':'main2','GATE_RUNNER':'nextest','FIXTURE_NEXTEST_EMPTY':'1'})
    check(out.returncode==1 and 'ran 0 tests' in out.stdout and 'GATE: ok' not in out.stdout,out.stdout)
    out=run('part-red-main2',exclusive='0',overlap='0',fail='rust',extra={'GATE_FULL':'1','GATE_SHARD':'main2','GATE_RUNNER':'nextest'})
    check(out.returncode==1 and 'GATE: tests FAILED' in out.stdout and 'GATE: ok' not in out.stdout,out.stdout)
    (tree/'.config/nextest.toml').unlink()
    out=run('part-no-toml',exclusive='0',overlap='0',extra={'GATE_FULL':'1','GATE_SHARD':'main2','GATE_RUNNER':'auto'})
    check(out.returncode==2 and 'requires cargo nextest' in out.stdout,out.stdout)
    put(tree/'.config/nextest.toml','[profile.default]\ntest-threads = 4\n')
    # Parallel pre-compile checks: check-leaks.sh overlaps fast checks (i18n-extract.py) and red leak stops before compile.
    put(tree/'scripts/check-leaks.sh','''#!/bin/sh
touch "$FIXTURE_EVENTS/leaks.start"
if [ "${FIXTURE_LEAK_OVERLAP:-0}" = 1 ]; then
    i=0
    while [ ! -f "$FIXTURE_EVENTS/i18n.start" ] && [ "$i" -lt 200 ]; do sleep 0.01; i=$((i+1)); done
    [ -f "$FIXTURE_EVENTS/i18n.start" ] || { echo "leak scan did not overlap fast checks"; exit 1; }
fi
[ "${FIXTURE_LEAK_FAIL:-0}" = 0 ] || { echo "FINDING leak test:1"; exit 1; }
exit 0
''')
    put(tree/'scripts/i18n-extract.py','''import os, pathlib, sys, time
ev = pathlib.Path(os.environ["FIXTURE_EVENTS"])
(ev / "i18n.start").touch()
if os.environ.get("FIXTURE_LEAK_OVERLAP") == "1":
    until = time.monotonic() + 3
    while not (ev / "leaks.start").exists():
        if time.monotonic() > until: sys.exit("fast checks did not overlap leak scan")
        time.sleep(0.01)
''')
    out=run('leaks-fast-overlap',exclusive='0',overlap='0',extra={'FIXTURE_LEAK_OVERLAP':'1','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==0 and 'gate: leak scan ok' in out.stdout and 'gate: fast checks ok: i18n-extract.py' in out.stdout,out.stdout)
    out=run('leaks-fail-fast',exclusive='0',overlap='0',extra={'FIXTURE_LEAK_FAIL':'1','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==1 and 'GATE: leak scan FAILED' in out.stdout and not (events/'check-linux').exists(),out.stdout)
    (tree/'scripts/check-leaks.sh').unlink()
    (tree/'scripts/i18n-extract.py').unlink()
    # Parallel cheap checks + gate self-tests overlap when GATE_CHEAP_PARALLEL=1, and serial fallback keeps order.
    put(tree/'scripts/preflight.sh','#!/bin/sh\nexit 0\n')
    put(tree/'scripts/test-run-tmp.sh','''#!/bin/sh
touch "$FIXTURE_EVENTS/self.start"
if [ "${FIXTURE_CHEAP_OVERLAP:-0}" = 1 ]; then
    i=0
    while [ ! -f "$FIXTURE_EVENTS/cheap.start" ] && [ "$i" -lt 200 ]; do sleep 0.01; i=$((i+1)); done
    [ -f "$FIXTURE_EVENTS/cheap.start" ] || { echo "self-test did not overlap cheap checks"; exit 1; }
fi
touch "$FIXTURE_EVENTS/self.end"
[ "${FIXTURE_SELF_FAIL:-0}" = 0 ] || { echo "self-test red"; exit 1; }
exit 0
''')
    orig_cargo=(bins/'cargo').read_text()
    put(bins/'cargo',orig_cargo.replace(' *" --doc "*)', ''' *" doc_checks:: "*)
  touch "$FIXTURE_EVENTS/cheap.start"
  if [ "${FIXTURE_CHEAP_OVERLAP:-0}" = 1 ]; then
   i=0
   while [ ! -f "$FIXTURE_EVENTS/self.start" ] && [ "$i" -lt 200 ]; do sleep 0.01; i=$((i+1)); done
   [ -f "$FIXTURE_EVENTS/self.start" ] || { echo "cheap checks did not overlap self-tests"; exit 1; }
  fi
  [ "${FIXTURE_CHEAP_FAIL:-0}" = 0 ] || exit 1
  echo 'test result: ok. 1 passed'; exit 0 ;;
 *" document_check:: "*|*" manual:: "*|*" i18n:: "*) echo 'test result: ok. 1 passed'; exit 0 ;;
 *" --doc "*)'''))
    (tree/'.gate-changed').write_text('scripts/run-tmp.sh\n')
    out=run('cheap-self-overlap',exclusive='0',overlap='0',extra={'GATE_CHEAP_PARALLEL':'1','FIXTURE_CHEAP_OVERLAP':'1','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==0 and 'gate: cheap checks ok' in out.stdout and (events/'self.end').exists(),out.stdout)
    out=run('cheap-self-red',exclusive='0',overlap='0',extra={'GATE_CHEAP_PARALLEL':'1','FIXTURE_SELF_FAIL':'1','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==1 and 'run-folder script tests FAILED' in out.stdout and not (events/'rust.start').exists(),out.stdout)
    out=run('cheap-red',exclusive='0',overlap='0',extra={'GATE_CHEAP_PARALLEL':'1','FIXTURE_CHEAP_FAIL':'1','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==1 and 'GATE: cheap checks FAILED' in out.stdout and not (events/'rust.start').exists(),out.stdout)
    out=run('cheap-serial',exclusive='0',overlap='0',extra={'GATE_CHEAP_PARALLEL':'0','GATE_BRICK_PARALLEL':'0'})
    check(out.returncode==0 and (events/'self.end').exists(),out.stdout)
    put(bins/'cargo',orig_cargo)
    (tree/'scripts/preflight.sh').unlink()
    (tree/'scripts/test-run-tmp.sh').unlink()
    (tree/'.gate-changed').write_text('src/player.rs\n')
    out=run('shared','0','0')
    check(out.returncode==0 and not(events/'build').exists(),out.stdout)
    check(all((events/f'{lane}.start').read_text()=='all' for lane in ('rust','launcher','small')),"serial fallback affinity")
    for lane, verdict in [('launcher','launcher tests FAILED'),('small','verify-device tests FAILED'),('rust','tests FAILED')]:
        out=run('red-'+lane,fail=lane)
        check(out.returncode==1 and verdict in out.stdout and 'GATE: ok' not in out.stdout,out.stdout)
    out=run('killed',kill='1')
    check(out.returncode==1 and 'shell test coordinator FAILED' in out.stdout and 'GATE: ok' not in out.stdout,out.stdout)
    check(not(events/'timing').exists(),"incomplete lane never permits timing")
    # The optional JVM stage runs only when copied into this fixture; it never
    # calls the real checkout's compiler or production reader runner.
    companion=tree/'scripts/android/test/file-reader-rule.sh'
    for rc,word in [('0','passed'),('77','SKIPPED'),('1','FAILED')]:
        put(companion,'#!/bin/sh\n[ "$1" = --if-available ] || exit 2\nprintf done >"$FIXTURE_EVENTS/jvm"\nexit '+rc+'\n')
        out=run('jvm-'+rc)
        check((events/'jvm').exists(),'selected JVM fixture executed')
        check(('JVM file-reader companion '+word) in out.stdout,out.stdout)
        check((out.returncode==0)==(rc in ('0','77')),'real JVM failure must stay red; absence is explicit')
    companion.unlink()
    # Production aborts the inherited process group; no separate session/cgroup
    # may let a lane escape. This is only our own isolated fixture group.
    for p in events.iterdir():p.unlink()
    abort_env=dict(env,GATE_EXCLUSIVE='1',FIXTURE_OVERLAP='1',FIXTURE_BLOCK='1')
    with (logs/'abort.log').open('w') as stream:
        process=subprocess.Popen(['sh',str(tree/'scripts/gate.sh'),str(tree)],env=abort_env,stdout=stream,stderr=subprocess.STDOUT,start_new_session=True)
        try:
            import time
            until=time.monotonic()+5
            # Each lane's number, not only its file: a reader can see the file before its digits.
            def pid_of(lane):
                try: text=(events/f'{lane}.pid').read_text().strip()
                except FileNotFoundError: return None
                return int(text) if text.isdigit() else None
            while not all(pid_of(lane) for lane in ('rust','launcher','small','brick')):
                if time.monotonic()>until:raise AssertionError('abort fixture never started every lane')
                time.sleep(.005)
            pids=[pid_of(lane) for lane in ('rust','launcher','small','brick')]
            os.killpg(process.pid,signal.SIGTERM)
            check(process.wait(timeout=5)!=0,'group abort cannot pass')
            def active():
                for pid in pids:
                    try: state=Path(f'/proc/{pid}/stat').read_text().split(') ')[1]
                    except (FileNotFoundError, ProcessLookupError): continue  # the lane ended between the listing and the read
                    if not state.startswith('Z'):return True
                return False
            until=time.monotonic()+2
            while active() and time.monotonic()<until:time.sleep(.005)
            check(not active(),'aborted lane survived')
            check(not list(root.glob('gate-rc.*')),'aborted gate removes fresh result/cache directory')
        finally:
            if process.poll() is None:
                os.killpg(process.pid,signal.SIGKILL)
                process.wait()
print(f'{checks} gate scheduling checks passed (including all 65535 nonempty CPU caps)')
