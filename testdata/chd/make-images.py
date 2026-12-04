import struct, sys, os
S=2048
def rec(name, extent, size, d):
    r=bytearray(33+len(name)); r[0]=len(r)
    for at,v in ((2,extent),(10,size)):
        r[at:at+4]=struct.pack('<I',v); r[at+4:at+8]=struct.pack('>I',v)
    r[25]=2 if d else 0; r[32]=len(name); r[33:]=name; return bytes(r)
def iso(files, pad_to=40):
    sec=[bytearray(S) for _ in range(20)]
    p=sec[16]; p[0]=1; p[1:6]=b'CD001'; p[6]=1; p[40:51]=b'PLAYSTATION'
    root=rec(b'\0',18,S,True); p[156:156+len(root)]=root
    recs=[rec(b'\0',18,S,True),rec(b'\1',18,S,True)]
    for n,c in files:
        recs.append(rec(n.encode()+b';1',len(sec),len(c),False))
        for i in range(0,max(len(c),1),S):
            b=bytearray(S); ch=c[i:i+S]; b[:len(ch)]=ch; sec.append(b)
    at=0
    for r in recs: sec[18][at:at+len(r)]=r; at+=len(r)
    while len(sec)<pad_to: sec.append(bytearray(S))
    return sec
def raw(sectors, data):
    out=bytearray()
    for i,s in enumerate(sectors):
        r=bytearray(2352); r[1:11]=b'\xff'*10
        m,ss,f=(i+150)//4500,((i+150)//75)%60,(i+150)%75
        r[12:15]=bytes(int(str(x),16) for x in (m,ss,f)); r[15]=1 if data==16 else 2
        if data==24: r[16:20]=b'\0\0\x08\0'; r[20:24]=b'\0\0\x08\0'
        r[data:data+S]=s; out+=r
    return bytes(out)
o=sys.argv[1]
ps1=iso([("SYSTEM.CNF",b"BOOT = cdrom:\\SLES_556.73;1\r\nTCB = 4\r\n")])
open(f"{o}/ps1.bin","wb").write(raw(ps1,24))
open(f"{o}/ps1.cue","w").write('FILE "ps1.bin" BINARY\n  TRACK 01 MODE2/2352\n    INDEX 01 00:00:00\n')
ps2=iso([("SYSTEM.CNF",b"BOOT2 = cdrom0:\\SLUS_209.46;1\r\nVER = 1.00\r\n")], 64)
open(f"{o}/ps2.iso","wb").write(b''.join(ps2))
psp=iso([("UMD_DATA.BIN",b"ULUS-10041|0001|G|")], 64)
open(f"{o}/psp.iso","wb").write(b''.join(psp))
sat=iso([]); sat[0][0:16]=b'SEGA SEGASATURN '; sat[0][0x20:0x2A]=b'MK-81009  '
open(f"{o}/sat.bin","wb").write(raw(sat,16))
open(f"{o}/sat.cue","w").write('FILE "sat.bin" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n')
dc1=iso([]); dc3=[bytearray(S) for _ in range(40)]; dc3[0][0:16]=b'SEGA SEGAKATANA '; dc3[0][0x40:0x4A]=b'T-8101N   '
open(f"{o}/track01.bin","wb").write(raw(dc1,16)); open(f"{o}/track02.raw","wb").write(b'\0'*2352*302)
open(f"{o}/track03.bin","wb").write(raw(dc3,16))
open(f"{o}/dc.gdi","w").write('3\n1 0 4 2352 track01.bin 0\n2 450 0 2352 track02.raw 0\n3 45000 4 2352 track03.bin 0\n')
