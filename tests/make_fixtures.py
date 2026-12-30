"""Makes the archives that the tests unpack: ordinary, old, broken and hostile ones."""
import bz2, gzip, io, lzma, os, random, struct, subprocess, sys, tarfile, zipfile

out = sys.argv[1]
os.makedirs(out, exist_ok=True)
os.chdir(out)
random.seed(1)


def make(name, files, method=zipfile.ZIP_DEFLATED):
    with zipfile.ZipFile(name, "w", method) as z:
        for n, data in files:
            z.writestr(n, data)


many = [(f"report/part{i % 7}/file{i}.txt", f"line {i}\n" * (i * 40)) for i in range(300)]
make("one-folder.zip", many)
make("loose.zip", [("a.txt", "A"), ("b/c.txt", "C"), ("empty/", ""), ("zero.txt", "")])
make("one-file.zip", [("notes.txt", "hello")])
make("lzma.zip", [("a.txt", "A" * 5000), ("b.txt", "B")], zipfile.ZIP_LZMA)
make("bzip2.zip", [("a.txt", "A" * 5000), ("b.txt", "B")], zipfile.ZIP_BZIP2)
make("nothing.zip", [])

# Names that try to leave the folder
make("evil.zip", [("../up.txt", "x"), ("..\\..\\up2.txt", "x"), ("a/../../up3.txt", "x"), (".. /up4.txt", "x"),
                  ("/abs.txt", "kept"), ("C:\\Windows\\drive.txt", "kept"), ("doc.txt:hidden.exe", "kept"),
                  ("CON.txt", "kept"), ("nul", "kept"), ("tail. . .", "kept"), ("ok.txt", "kept"),
                  ("cv\u202efdp.exe", "kept")])
link = zipfile.ZipInfo("way-out")
link.create_system, link.external_attr = 3, 0o120777 << 16
with zipfile.ZipFile("link.zip", "w") as z:
    z.writestr(link, "/tmp")
    z.writestr("way-out/planted.txt", "x")
    z.writestr("fine.txt", "fine")
make("same-name.zip", [("a.txt", "1"), ("A.txt", "2"), ("sub/x", "3")])

# Names in old local encodings, without the flag that says so
def legacy(name, encoding, names):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        fake = {}
        for i, n in enumerate(names):
            raw = n.encode(encoding)
            stand_in = f"{i}".rjust(len(raw), "_")
            fake[stand_in.encode()] = raw
            z.writestr(stand_in, "x")
    data = buf.getvalue()
    for a, b in fake.items():
        data = data.replace(a, b)
    open(name, "wb").write(data)

legacy("japanese.zip", "shift_jis", ["新しいフォルダー/写真の説明.txt", "新しいフォルダー/会議の資料.txt"])
legacy("chinese.zip", "big5", ["新增資料夾/會議記錄與報告.txt", "新增資料夾/照片說明文件.txt"])
legacy("western.zip", "cp437", ["résumé.txt", "Müller.txt"])

# Damage
data = bytearray(open("one-folder.zip", "rb").read())
open("cut-short.zip", "wb").write(data[: len(data) // 2])
at = data.find(b"file250.txt") + 40
data[at:at + 20] = bytes(20)
open("damaged.zip", "wb").write(data)
open("not-an-archive.zip", "wb").write(b"<html>404 Not found</html>" * 20)
open("no-bytes.zip", "wb").write(b"")

# Bombs: one says how big it is, one lies about it
chunk = bytes(1 << 20)
with zipfile.ZipFile("bomb.zip", "w", zipfile.ZIP_DEFLATED) as z:
    with z.open("zeros.bin", "w", force_zip64=True) as f:
        for _ in range(2100):
            f.write(chunk)
data = open("bomb.zip", "rb").read()
def lie(data):
    with zipfile.ZipFile("bomb.zip") as z:
        size = z.getinfo("zeros.bin").file_size
    return data.replace(struct.pack("<Q", size), struct.pack("<Q", 1000)).replace(struct.pack("<I", size), struct.pack("<I", 1000))
open("lying-bomb.zip", "wb").write(lie(data))
with gzip.open("bomb.gz", "wb", 9) as f:
    for _ in range(2100):
        f.write(chunk)

# Tar family
def tar(name, mode):
    with tarfile.open(name, mode) as t:
        for n, d in [("top/a.txt", b"A" * 9000), ("top/deep/b.txt", b"B"), ("../out.txt", b"x")]:
            i = tarfile.TarInfo(n)
            i.size, i.mtime = len(d), 1600000000
            t.addfile(i, io.BytesIO(d))
        i = tarfile.TarInfo("top/link")
        i.type, i.linkname = tarfile.SYMTYPE, "/etc/passwd"
        t.addfile(i)
for ext in ["", ".gz", ".bz2", ".xz"]:
    tar(f"files.tar{ext}", f"w:{ext[1:]}")
subprocess.run(["zstd", "-qf", "files.tar"], check=False)
open("notes.txt.gz", "wb").write(gzip.compress(b"plain notes"))
open("notes.txt.xz", "wb").write(lzma.compress(b"plain notes"))
os.replace("files.tar.gz", "misnamed.zip")

# Made by 7-Zip
os.makedirs("src/pics", exist_ok=True)
open("src/a.txt", "w").write("alpha\n" * 3000)
open("src/pics/b.bin", "wb").write(random.randbytes(300_000))
open("src/ünïcode 写真.txt", "w").write("names")
def seven(name, *args):
    if os.path.exists(name):
        os.remove(name)
    subprocess.run(["7z", "a", "-bso0", *args, name, "./src/*"], check=True)
seven("plain.7z")
seven("locked.7z", "-psecret")
seven("locked-names.7z", "-psecret", "-mhe=on")
seven("ppmd.7z", "-m0=ppmd")
seven("bcj.7z", "-m0=bcj2", "-m1=lzma2")
seven("aes.zip", "-tzip", "-psecret", "-mem=AES256")
seven("zipcrypto.zip", "-tzip", "-psecret", "-mem=ZipCrypto")
seven("deflate64.zip", "-tzip", "-mm=Deflate64")
data = bytearray(open("plain.7z", "rb").read())
data[len(data) // 2] ^= 0xFF
open("damaged.7z", "wb").write(data)
