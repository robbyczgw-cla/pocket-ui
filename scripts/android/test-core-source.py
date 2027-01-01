#!/usr/bin/env python3
"""Exercise the actual archive writer, and the whole builder with a stand-in toolchain, with real pinned Git repositories and
without running NDK builds."""
import ast,gzip,io,json,os,platform,shutil,subprocess,sys,tarfile,tempfile,unittest
from pathlib import Path

def git(p,*args): return subprocess.check_output(['git','-C',str(p),*args],stderr=subprocess.PIPE)
code=ast.parse(Path(__file__).with_name('build-cores.py').read_text())
functions=[n for n in code.body if isinstance(n,ast.FunctionDef) and n.name in('tracked','archive')]
exec(compile(ast.Module(body=functions,type_ignores=[]),'build-cores.py','exec'))

class SourceArchives(unittest.TestCase):
    def repo(self,path):
        path.mkdir();git(path,'init','-q');return path
    def commit(self,path):
        git(path,'add','.');git(path,'-c','user.name=Test','-c','user.email=test@example.invalid','commit','-qm','Pinned fixture')
    def test_a_configure_removed_submodule_header_is_still_in_corresponding_source(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);dep=self.repo(root/'dependency');(dep/'zconf.h').write_text('original pinned header\n');self.commit(dep)
            src=self.repo(root/'core');git(src,'-c','protocol.file.allow=always','submodule','add','-q',str(dep),'deps/zlib');self.commit(src)
            (src/'deps/zlib/zconf.h').unlink() # Upstream zlib's CMake moves this tracked file while configuring.
            dest=root/'source.tar.gz';archive(src,dest,'core-pinned')
            with tarfile.open(dest) as tar:
                self.assertEqual(tar.extractfile('core-pinned/deps/zlib/zconf.h').read(),b'original pinned header\n')
    def test_a_failed_archive_is_not_mistaken_for_complete_source_on_retry(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);src=self.repo(root/'core');(src/'file').write_text('source');self.commit(src)
            # An unreadable/untracked entry forces failure after the writer opens its output.
            real_git=globals()['git']
            def bad_git(p,*args):
                if args[:1]==('ls-files',): return b'gone\0'
                return real_git(p,*args)
            globals()['git']=bad_git;dest=root/'source.tar.gz'
            try:
                with self.assertRaises(subprocess.CalledProcessError):archive(src,dest,'core-pinned')
                self.assertFalse(dest.exists(),'A partial source archive must never be accepted on the next build')
            finally:globals()['git']=real_git
    def test_extra_files_land_in_corresponding_source_archive(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);src=self.repo(root/'core');(src/'file').write_text('source');self.commit(src)
            (src/'src').mkdir();(src/'src/gpu_scale.h').write_text('/* header */\n')
            dest=root/'source.tar.gz';archive(src,dest,'core-pinned',(),('src/gpu_scale.h',))
            with tarfile.open(dest) as tar:
                self.assertEqual(tar.extractfile('core-pinned/src/gpu_scale.h').read(),b'/* header */\n')

class PinnedLibraryWithoutSubmodule(unittest.TestCase):
    """arqGBA names Arqulators by a relative submodule URL, which a checkout without an origin can't fetch. The lock pins it under
    submodule_revisions with `submodules: []`: its source, licence files and inline notices belong to the core all the same."""
    LIBRARY={'CMakeLists.txt':'project(library)\n','LICENSE':'library licence\n','LICENSES/ISC-part.txt':'isc text\n',
             'deps/common/a.c':'/* Copyright (C) A\n * Permission is hereby granted, free of charge */\nint a;\n',
             'deps/common/b.h':'/* Copyright (C) B\n * Permission is hereby granted, free of charge */\n',
             'deps/common/same.h':'/* Copyright (C) B\n * Permission is hereby granted, free of charge */\n'}
    def repo(self,path,files,link=None):
        path.mkdir(parents=True);git(path,'init','-q')
        for name,text in files.items():
            (path/name).parent.mkdir(parents=True,exist_ok=True);(path/name).write_text(text)
        git(path,'add','.')
        if link:git(path,'update-index','--add','--cacheinfo','160000,'+link[1]+','+link[0])
        git(path,'-c','user.name=Test','-c','user.email=test@example.invalid','commit','-qm','Pinned fixture')
        return git(path,'rev-parse','HEAD').decode().strip()
    def test_its_source_licences_and_notices_are_the_cores(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve();up=root/'upstream'
            library=self.repo(up/'library.git',self.LIBRARY)
            core=self.repo(up/'core.git',{'LICENSE':'core licence\n','main.c':'int main;\n',
                '.gitmodules':'[submodule "library"]\n\tpath = library\n\turl = ../nowhere.git\n'},('library',library))
            tree=root/'tree';(tree/'scripts/android').mkdir(parents=True);(tree/'android').mkdir()
            shutil.copy(Path(__file__).with_name('build-cores.py'),tree/'scripts/android/build-cores.py')
            (tree/'android/cores.lock.json').write_text(json.dumps({'format':1,'abi':'arm64-v8a','api':26,'ndk':'1.2.3','cores':[
                {'id':'demo','systems':['gba'],'source':str(up/'core'),'revision':core,'licence':'GPL-2.0-or-later','evidence':['LICENSE','library/LICENSE','library/LICENSES/ISC-part.txt'],
                 'builder':'cmake','target':'demo','binary':'demo.so','options':[],'submodules':[],
                 'submodule_revisions':{'library':{'source':str(up/'library'),'revision':library}}}]}))
            # The toolchain: cmake leaves a file, readelf describes an aligned ARM64 library.
            host='darwin-x86_64'if platform.system()=='Darwin'else'linux-x86_64'
            ndk=root/'ndk';tools=ndk/'toolchains/llvm/prebuilt'/host/'bin';tools.mkdir(parents=True)
            (ndk/'source.properties').write_text('Pkg.Revision = 1.2.3\n')
            for name in('NOTICE','NOTICE.toolchain'):(ndk/name).write_text(name)
            path=root/'path';path.mkdir()
            for file,script in[(tools/'llvm-strip','exit 0'),(tools/'llvm-readelf','echo "  Machine: AArch64"; echo "  LOAD 0x0 0x0 0x0 0x1 0x1 R E 0x4000"'),
                               (path/'cmake','[ "$1" = --build ] || exit 0\nmkdir -p "$2"; echo library >"$2/demo.so"')]:
                file.write_text('#!/bin/sh\n'+script+'\n');file.chmod(0o755)
            cache=root/'cache'
            env={**os.environ,'ANDROID_NDK_HOME':str(ndk),'ANDROID_CORE_CACHE':str(cache),'ANDROID_RELEASE_SOURCES':'1','PATH':str(path)+os.pathsep+os.environ['PATH']}
            env.pop('ANDROID_CORES',None)
            # Twice: a second build finds both checkouts where the first left them.
            for _ in range(2):
                done=subprocess.run([sys.executable,'-I',str(tree/'scripts/android/build-cores.py')],env=env,capture_output=True,text=True)
                self.assertEqual(done.returncode,0,done.stderr)
            self.assertEqual(git(cache/'source/demo','rev-parse','HEAD').decode().strip(),core,'the core stays at its own pin')
            entry=json.loads((cache/'manifest.json').read_text())['cores'][0]
            assets={n['asset']for n in entry['notices']}
            self.assertLessEqual({'demo--LICENSE','demo--library--LICENSE','demo--library--LICENSES--ISC-part.txt','demo--INLINE-NOTICES.txt'},assets)
            inline=(cache/'licences/demo--INLINE-NOTICES.txt').read_text()
            self.assertEqual(inline.count('Permission is hereby granted'),2,'every different notice once')
            self.assertIn('library/deps/common/a.c\n',inline)
            with tarfile.open(cache/'corresponding-source'/entry['corresponding_source']) as tar:
                names={n.split('/',1)[1]for n in tar.getnames()}
            self.assertEqual(names,{'LICENSE','main.c','.gitmodules',*('library/'+n for n in self.LIBRARY)},'the tree the core builds from')

if __name__=='__main__':unittest.main()
