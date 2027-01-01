#!/usr/bin/env python3
"""Pinned local NDK builds, immutable source archives and complete licence notices. No hosted CI."""
import gzip,hashlib,io,json,os,platform,re,shutil,subprocess,tarfile
from pathlib import Path
ROOT=Path(__file__).resolve().parents[2]
os.chdir(ROOT)
all_lock=json.loads((ROOT/'android/cores.lock.json').read_text())
lock=all_lock
selected=set(os.environ.get('ANDROID_CORES','').split())
if selected:
    assert selected<={c['id']for c in all_lock['cores']},'Unknown requested core'
    lock={**all_lock,'cores':[c for c in all_lock['cores']if c['id']in selected]}
sdk=Path(os.environ.get('ANDROID_HOME',str(Path.home()/'Library/Android/sdk')))
ndk=Path(os.environ.get('ANDROID_NDK_HOME',str(sdk/'ndk'/lock['ndk'])))
host='darwin-x86_64'if platform.system()=='Darwin'else'linux-x86_64'
tools=ndk/'toolchains/llvm/prebuilt'/host/'bin'
assert tools.is_dir(),f'Missing NDK toolchain: {tools}'
assert re.search(r'^Pkg.Revision\s*=\s*'+re.escape(lock['ndk'])+r'\s*$',(ndk/'source.properties').read_text(),re.M),'The core lock requires the recorded NDK revision'
# Resolve a shared cache symlink before passing source paths to CMake: its source directory must stay stable across exports.
out=Path(os.environ.get('ANDROID_CORE_CACHE',str(ROOT/'android/build/cores'))).resolve()
for name in ['source','build','lib','licences','corresponding-source']:(out/name).mkdir(parents=True,exist_ok=True)
# Android 15+ devices may use 16 KB memory pages: every LOAD segment of every packaged library must be aligned to 16 KB
# (NDK 27 still links with 4 KB unless told otherwise). Checked below for each finished core; scripts/android/release-check.sh
# checks the whole APK.
PAGE='-Wl,-z,max-page-size=16384 -Wl,-z,common-page-size=16384'
def run(args,cwd=None):subprocess.run([str(a)for a in args],cwd=cwd,check=True)
def git(p,*args):return subprocess.check_output(['git','-C',str(p),*args])
def sha(p):return hashlib.sha256(p.read_bytes()).hexdigest()
ARCHIVE_SUFFIXES=('.zip','.gz','.tgz','.xz','.bz2','.zst','.7z','.tar','.rar','.jar')
def is_binary_licence(p):
    """An archive or binary blob that only sits among licence files; never shipped as a licence text."""
    if p.name.lower().endswith(ARCHIVE_SUFFIXES):return True
    with open(p,'rb')as f:return b'\0'in f.read(8192)
def load_alignments(binary):
    return [int(m,16)for m in re.findall(r'^\s*LOAD\s.*\s(0x[0-9a-fA-F]+)\s*$',subprocess.check_output([str(tools/'llvm-readelf'),'-lW',str(binary)],text=True),re.M)]
def tracked(base,nested=()):
    """Every tracked file of a checkout and its submodules, relative to it (git's list has no build outputs). `nested`: checkouts
    inside it that submodule_revisions fetched without `git submodule`; git's own list stops at their gitlink."""
    names=[raw for raw in git(base,'ls-files','--recurse-submodules','-z').split(b'\0') if raw]
    for sub in nested:
        link=os.fsencode(sub)
        if any(name.startswith(link+b'/')for name in names):continue # a submodule git knows: listed already
        names=[name for name in names if name!=link]+[link+b'/'+name for name in tracked(base/sub)]
    return names
def is_left_out(name,left_out):
    return any(name==rel or name.startswith(rel+'/')for rel in left_out)
def archive(src,dest,prefix,dependencies=(),extra_files=(),nested=(),left_out=()):
    files=[]
    seen={('',raw)for raw in tracked(src,nested)if is_left_out(os.fsdecode(raw),left_out)}
    for base,namespace in [(src,''),*[(p,'third-party/'+p.name+'/')for p in dependencies]]:
        for raw in tracked(base,nested if base==src else()):
            key=(namespace,raw)
            if key not in seen:seen.add(key);files.append((base,namespace,raw))
    for rel in extra_files:
        raw=os.fsencode(rel)
        if ('',raw)not in seen:seen.add(('',raw));files.append((src,'',raw))
    # Never leave a truncated tarball looking complete after a failed write; a retry must rebuild it.
    part=dest.with_name(dest.name+'.part')
    try:
        with part.open('wb')as raw,gzip.GzipFile(fileobj=raw,mode='wb',mtime=0,filename='')as gz,tarfile.open(fileobj=gz,mode='w|')as tar:
            for base,namespace,name in sorted(files,key=lambda row:(row[1],row[2])):
                relative=os.fsdecode(name);p=base/relative
                if not p.exists():
                    # zlib's configure moves tracked zconf.h. A recursive ls-files names it from the outer core,
                    # but its blob belongs to the owning submodule, not to the outer repository's HEAD tree.
                    parent=p.parent
                    while not parent.exists():parent=parent.parent
                    owner=Path(git(parent,'rev-parse','--show-toplevel').decode().strip())
                    data=git(owner,'show','HEAD:'+p.relative_to(owner).as_posix())
                    info=tarfile.TarInfo(prefix+'/'+namespace+relative);info.size=len(data);tar.addfile(info,io.BytesIO(data));continue
                info=tar.gettarinfo(str(p),arcname=prefix+'/'+namespace+relative)
                info.uid=info.gid=info.mtime=0;info.uname=info.gname=''
                if info.isfile():
                    with p.open('rb')as f:tar.addfile(info,f)
                else:tar.addfile(info)
        part.replace(dest)
    except BaseException:
        if part.exists():part.unlink()
        raise
# NDK runtimes carry their own notices, including the static C++ runtime in C++ cores.
for name in ['NOTICE','NOTICE.toolchain']:
    shutil.copyfile(ndk/name,out/'licences'/('NDK-'+name+'.txt'))
manifest=[]
for core in lock['cores']:
    cid=core['id']
    src=out/'source'/cid;src.mkdir(exist_ok=True)
    if not(src/'.git').exists():run(['git','init','-q',src])
    rev=core['revision']
    if subprocess.run(['git','-C',str(src),'cat-file','-e',rev+'^{commit}'],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL).returncode:
        run(['git','-C',src,'fetch','--depth','1',core['source']+'.git',rev])
    run(['git','-C',src,'checkout','--detach','-q',rev])
    cached_files={}
    for raw in git(src,'diff','--name-only','-z').split(b'\0'):
        if raw:
            p=src/os.fsdecode(raw)
            if p.is_file():cached_files[p]=(p.read_bytes(),p.stat())
    patches=[]
    for item in core.get('patches',[]):
        patch=ROOT/item['path'];assert sha(patch)==item['sha256'],'Changed recorded core patch'
        patches.append(patch)
    # Reverse previously applied patches in reverse order before updating submodules so stacked patches peel cleanly on rebuilds.
    for patch in reversed(patches):
        if subprocess.run(['git','-C',str(src),'apply','--reverse','--check',str(patch)],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL).returncode==0:run(['git','-C',src,'apply','--reverse',patch])
    # Optional path list skips unrelated standalone UI/renderer dependencies. Gitlinks pin every selected revision.
    if(src/'.gitmodules').exists() and core.get('submodules',None)!=[]:
        run(['git','-C',src,'submodule','update','--init','--recursive','--depth','1',*core.get('submodules',[])])
    # Optional pinned submodule revisions (e.g. advancing a wrapper's engine submodule to a vetted commit).
    for sub_rel,sub_spec in core.get('submodule_revisions',{}).items():
        sub=src/sub_rel;sub_rev=sub_spec['revision']
        # Not fetched above (a relative URL in .gitmodules, `submodules: []`): a checkout of its own. Without it, every git
        # command below would act on the core's own repository instead.
        if not(sub/'.git').exists():sub.mkdir(parents=True,exist_ok=True);run(['git','init','-q',sub])
        if subprocess.run(['git','-C',str(sub),'cat-file','-e',sub_rev+'^{commit}'],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL).returncode:
            run(['git','-C',sub,'fetch','--depth','1',sub_spec['source']+'.git',sub_rev])
        run(['git','-C',sub,'checkout','--detach','-q',sub_rev])
        # What an earlier build left out (below) comes back first, so the checkout is the pinned one.
        for rel in core.get('left_out',[]):
            if rel.startswith(sub_rel+'/'):run(['git','-C',sub,'checkout','-q','HEAD','--',rel[len(sub_rel)+1:]])
        assert git(sub,'rev-parse','HEAD').decode().strip()==sub_rev,f'Unpinned submodule revision: {cid}/{sub_rel}'
        assert subprocess.run(['git','-C',str(sub),'diff','--quiet','HEAD','--']).returncode==0,f'Modified core submodule: {cid}/{sub_rel}'
    extra_dests=[]
    for item in core.get('extra_files',[]):
        src_file=ROOT/item['src'];assert sha(src_file)==item['sha256'],'Changed recorded core extra file'
        rel=Path(item['dest']);assert not rel.is_absolute()and'..'not in rel.parts
        dest_file=src/rel;dest_file.parent.mkdir(parents=True,exist_ok=True)
        raw_bytes=src_file.read_bytes()
        if not dest_file.is_file()or dest_file.read_bytes()!=raw_bytes:dest_file.write_bytes(raw_bytes)
        extra_dests.append(rel.as_posix())
    assert subprocess.run(['git','-C',str(src),'diff','--quiet','--ignore-submodules=all','HEAD','--']).returncode==0,f'Modified core source: {cid}; refusing to label it as the pinned revision'
    for patch in patches:run(['git','-C',src,'apply',patch])
    # Files of a submodule that have no licence to pass them on: gone before the build, and not in the source archive.
    for rel in core.get('left_out',[]):
        assert any(rel.startswith(s+'/')for s in core.get('submodule_revisions',{}))and'..'not in Path(rel).parts,f'Only a pinned submodule can leave files out: {cid}/{rel}'
        shutil.rmtree(src/rel)
    for p,(content,stat)in cached_files.items():
        if p.is_file()and p.read_bytes()==content:os.utime(p,ns=(stat.st_atime_ns,stat.st_mtime_ns))
    # Order home -> ROOT -> out: in Clang 18 debug prefix maps are last-match-wins (and feed lld --build-id=sha1),
    # while macro prefix maps rewrite cache paths to /core-cache in both orders.
    prefix=f"-ffile-prefix-map={Path.home()}=/home-build -ffile-prefix-map={ROOT}=/pocket-ui -ffile-prefix-map={out}=/core-cache"
    os.environ['SOURCE_DATE_EPOCH']=git(src,'show','-s','--format=%ct',rev).decode().strip()
    fingerprint=b''.join(p.read_bytes()for p in patches)+b''.join((ROOT/e['src']).read_bytes()for e in core.get('extra_files',[]))+json.dumps(core.get('submodule_revisions',{}),sort_keys=True).encode()+''.join(core.get('left_out',[])).encode()
    patch_suffix='-'+hashlib.sha256(fingerprint).hexdigest()[:12]if(patches or extra_dests or core.get('submodule_revisions'))else''
    source=out/'corresponding-source'/f'{cid}-{rev}{patch_suffix}.tar.gz'
    notices=[]
    inline=[];seen_comments=set()
    jobs=os.environ.get('ANDROID_CORE_JOBS','4')
    if core['builder']=='cmake':
        build=out/'build'/cid
        run(['cmake','-S',src,'-B',build,'-G','Ninja',f'-DCMAKE_TOOLCHAIN_FILE={ndk}/build/cmake/android.toolchain.cmake','-DANDROID_ABI=arm64-v8a',f'-DANDROID_PLATFORM=android-{lock["api"]}','-DCMAKE_BUILD_TYPE=Release','-DANDROID_STL=c++_static',f'-DCMAKE_C_FLAGS={prefix}',f'-DCMAKE_CXX_FLAGS={prefix}','-DANDROID_SUPPORT_FLEXIBLE_PAGE_SIZES=ON',f'-DCMAKE_SHARED_LINKER_FLAGS={PAGE}',f'-DCMAKE_MODULE_LINKER_FLAGS={PAGE}',*['-D'+v for v in core['options']]])
        run(['cmake','--build',build,'--target',core['target'],'--parallel',jobs]);binary=build/core['binary']
    elif core['builder']=='gba_ds':
        # GBA DS links a position-independent static libmgba (patched with third_party/mgba-patches) and builds its
        # libretro core via Makefile (`make core`). Default Unix Makefiles generator produces flags.make for Makefile.
        build=out/'build'/cid;build.mkdir(parents=True,exist_ok=True)
        mgba_dep=core['fetch_dependencies']['mgba']
        mgba_src=build/'_deps'/'mgba-src';mgba_src.mkdir(parents=True,exist_ok=True)
        if not(mgba_src/'.git').exists():run(['git','init','-q',mgba_src])
        mrev=mgba_dep['revision']
        if subprocess.run(['git','-C',str(mgba_src),'cat-file','-e',mrev+'^{commit}'],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL).returncode:
            run(['git','-C',mgba_src,'fetch','--depth','1',mgba_dep['source']+'.git',mrev])
        pdir=src/'third_party/mgba-patches'
        patch_names=(pdir/'series').read_text().split()
        want_stamp=hashlib.sha256((mrev+'\n'+'\n'.join(patch_names)+'\n').encode()+b''.join((pdir/p).read_bytes()for p in patch_names)).hexdigest()
        stamp=build/'mgba-patches.stamp'
        head=subprocess.run(['git','-C',str(mgba_src),'rev-parse','HEAD'],capture_output=True,text=True).stdout.strip()
        if head!=mrev or not stamp.is_file() or stamp.read_text().strip()!=want_stamp:
            run(['git','-C',mgba_src,'checkout','--detach','-f','-q',mrev])
            for pname in patch_names:
                run(['git','-C',mgba_src,'apply',pdir/pname])
            stamp.write_text(want_stamp+'\n')
        mgba_build=build/'mgba'
        cpu='-march=armv8-a -mtune=cortex-a55'
        run(['cmake','-S',mgba_src,'-B',mgba_build,f'-DCMAKE_TOOLCHAIN_FILE={ndk}/build/cmake/android.toolchain.cmake','-DANDROID_ABI=arm64-v8a',f'-DANDROID_PLATFORM=android-{lock["api"]}','-DCMAKE_BUILD_TYPE=Release','-DANDROID_STL=c++_static',f'-DCMAKE_C_FLAGS={prefix} {cpu}',f'-DCMAKE_CXX_FLAGS={prefix} {cpu}','-DANDROID_SUPPORT_FLEXIBLE_PAGE_SIZES=ON',*['-D'+v for v in core['options']]])
        run(['cmake','--build',mgba_build,'--target','mgba','zlibstatic','--parallel',jobs])
        binary=build/core['binary']
        if binary.exists():
            aligns=load_alignments(binary)
            if not aligns or min(aligns)<16384:binary.unlink()
        cc=tools/f'aarch64-linux-android{lock["api"]}-clang'
        run(['make','-C',src,'-j'+jobs,'core','CC='+str(cc),'OPTFLAGS=-O2 '+prefix,'CORE_CPU='+cpu,'CORE_LDFLAGS=-shared -Wl,--version-script=src/libretro.T -Wl,--no-undefined -Wl,--exclude-libs,ALL '+PAGE,'CORE_LIBS=-lm','OUT='+str(build),'MGBA_SRC='+str(mgba_src),'MGBA_PIC='+str(mgba_build),'MGBA_BUILD='+str(mgba_build),'CORE_NAME='+core['binary']])
    else:
        build=src/core.get('directory','.')
        binary=build/core['binary']
        # Make does not track command-line linker flags. Discard just an old final library so the 16 KB flags take effect,
        # retaining expensive object files; CMake/Ninja tracks the changed link command itself.
        if binary.exists():
            aligns=load_alignments(binary)
            if not aligns or min(aligns)<16384:binary.unlink()
        cc=tools/f'aarch64-linux-android{lock["api"]}-clang'
        cxx=tools/f'aarch64-linux-android{lock["api"]}-clang++'
        run(['make','-C',build,'-j'+jobs,'platform=unix','CC='+str(cc)+' '+PAGE,'CXX='+str(cxx)+' -static-libstdc++ '+PAGE,'LD='+str(cxx)+' -static-libstdc++ '+PAGE,'AR='+str(tools/'llvm-ar'),'STRIP='+str(tools/'llvm-strip'),'GIT_VERSION='+rev[:7],*core['options']]);binary=build/core['binary']
    dependencies=[]
    if core.get('fetch_dependencies'):
        for name,dep in core['fetch_dependencies'].items():
            p=build/'_deps'/(name+'-src');assert git(p,'rev-parse','HEAD').decode().strip()==dep['revision'],f'Unpinned build dependency: {name}'
            dependencies.append(p)
    # Preserve all licence files, including embedded dependencies; the source archive preserves inline notices.
    source_files=[]
    for base in [src,*dependencies]:
        source_files.extend((base,raw)for raw in tracked(base,core.get('submodule_revisions',{})if base==src else()))
    for rel in extra_dests:
        source_files.append((src,os.fsencode(rel)))
    for base,raw in source_files:
        if not raw:continue
        relative=os.fsdecode(raw);p=base/relative
        relative=(base.name+'/'if base!=src else'')+relative
        # Licence texts only: an archive or other binary file in a licence folder (Dolphin's license_zstd.zip) is not a notice.
        if (p.name.lower().startswith(('license','licence','copying','copyright'))or any(part.lower()in ['licenses','licences']for part in p.parts))and p.is_file()and not is_binary_licence(p):
            dest=out/'licences'/(cid+'--'+relative.replace('/','--'))
            shutil.copyfile(p,dest);notices.append({'path':relative,'sha256':sha(p),'asset':dest.name})
        if p.suffix.lower()in ['.c','.cpp','.h','.hpp','.cc']and p.is_file():
            text=p.read_text(errors='replace')
            for comment in re.findall(r"/\*.*?\*/|(?m:(?:^[ \t]*//[^\n]*\n)+)",text,re.S):
                lower=comment.lower()
                if any(term in lower for term in ['permission is hereby granted','permission to use, copy','redistribution and use','this software is provided','general public license'])or('copyright'in lower and 'licen'in lower):
                    key=hashlib.sha256(comment.encode()).hexdigest()
                    if key not in seen_comments:seen_comments.add(key);inline.append(relative+'\n'+comment)
    if inline:
        dest=out/'licences'/(cid+'--INLINE-NOTICES.txt');dest.write_text('\n\n'.join(inline)+'\n')
        notices.append({'asset':dest.name,'sha256':sha(dest),'scope':'licence comments from pinned tracked source, including embedded dependencies'})
    evidence=[{'path':p,'sha256':sha(src/p)}for p in core['evidence']]
    source_evidence={}
    if os.environ.get('ANDROID_RELEASE_SOURCES')=='1':
        if not source.exists():archive(src,source,f'{cid}-{rev}',dependencies,extra_dests,core.get('submodule_revisions',{}),core.get('left_out',[]))
        source_evidence={'corresponding_source':source.name,'source_sha256':sha(source)}
    dest=out/'lib'/f'lib{cid}_libretro.so';shutil.copyfile(binary,dest)
    run([tools/'llvm-strip','--strip-unneeded',dest])
    # Fail if the build silently produced a host binary or depends on an unbundled C++ runtime.
    elf=subprocess.check_output([str(tools/'llvm-readelf'),'-h','-d',str(dest)],text=True)
    assert 'AArch64'in elf and 'libc++_shared.so'not in elf,f'Invalid ARM64 self-contained core: {cid}'
    if cid=='dsperate':
        # DSperate must dlopen libvulkan at runtime (never DT_NEEDED) so devices without Vulkan still load it cleanly,
        # and must be built with Vulkan 3D raster headers enabled (never silently dropped by CMake).
        assert 'libvulkan.so'not in elf,'DSperate must dlopen libvulkan.so at runtime, not link it directly'
        cache_txt=(out/'build'/cid/'CMakeCache.txt').read_text(errors='replace')
        assert re.search(r'^DSPERATE_VULKAN:BOOL=ON$',cache_txt,re.M),'DSperate built without Vulkan 3D raster'
        assert b'dsperate_gpu3d_scale'in dest.read_bytes(),'DSperate binary missing dsperate_gpu3d_scale option'
    aligns=load_alignments(dest)
    assert aligns and min(aligns)>=16384,f'Core {cid} is not aligned for 16 KB pages (LOAD alignments {[hex(a)for a in aligns]})'
    system_assets={}
    system_asset_dirs={'ppsspp':'assets','dolphin':'Data/Sys'}
    if cid in system_asset_dirs:
        asset_root=system_asset_dirs[cid]
        assets=[]
        for raw in sorted(git(src,'ls-files','-z',asset_root).split(b'\0')):
            if not raw:continue
            p=src/os.fsdecode(raw)
            if p.is_file():assets.append({'path':p.relative_to(src/asset_root).as_posix(),'sha256':sha(p),'bytes':p.stat().st_size})
        assert assets,f'Missing {cid} system assets in {asset_root}'
        system_assets={'system_assets':assets}
    manifest.append({**core,'sha256':sha(dest),'bytes':dest.stat().st_size,'notices':notices,'evidence':evidence,**source_evidence,**system_assets})
built_ids=[c['id']for c in manifest]
if selected and (out/'manifest.json').exists():
    old=json.loads((out/'manifest.json').read_text()).get('cores',[])
    by_id={c['id']:c for c in old}
    for c in manifest:by_id[c['id']]=c
    manifest=[by_id[c['id']]for c in all_lock['cores']if c['id']in by_id]
(out/'manifest.json').write_text(json.dumps({**{k:all_lock[k]for k in ['format','abi','api','ndk']},'cores':manifest},indent=2)+'\n')
print('Built '+', '.join(built_ids))
