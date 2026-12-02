#!/usr/bin/env python3
"""Vérifie qu'un installeur NSIS est intact (même contrôle que celui que fait l'installeur
au lancement sous Windows), et affiche sa taille et son empreinte SHA-256.

Usage : python3 scripts/check_nsis.py chemin/vers/inspecto_vX.Y.Z_windows_setup.exe
"""
import hashlib
import struct
import sys
import zlib

path = sys.argv[1]
data = open(path, "rb").read()
print(f"Size: {len(data)} bytes")
print(f"SHA-256: {hashlib.sha256(data).hexdigest()}")

# L'en-tête NSIS est aligné sur 512 octets et commence par flags, 0xDEADBEEF, "NullsoftInst".
pos = 512
while pos + 28 <= len(data) and data[pos + 4:pos + 20] != b"\xef\xbe\xad\xdeNullsoftInst":
    pos += 512
if pos + 28 > len(data):
    sys.exit("NOT an NSIS installer (header not found).")
total = struct.unpack("<i", data[pos + 24:pos + 28])[0]
end = pos + total
if end > len(data):
    sys.exit(f"DAMAGED: the file is shorter than announced ({len(data)} bytes, {end} expected): truncated copy.")
stored = struct.unpack("<I", data[end - 4:end])[0]
# Le contrôle de NSIS porte sur tout le fichier après les 512 premiers octets.
computed = zlib.crc32(data[512:end - 4]) & 0xFFFFFFFF
if computed == stored:
    extra = len(data) - end
    print("OK: the installer is intact." + (f" ({extra} extra bytes at the end, e.g. a signature)" if extra else ""))
else:
    sys.exit(f"DAMAGED: integrity check fails (stored {stored:08x}, computed {computed:08x}).")
