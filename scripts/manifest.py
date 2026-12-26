"""Validate the Windows resources in both Release assets, then pin their locations."""
import base64
import hashlib
import json
import os
from pathlib import Path
import struct
import tomllib

RESOURCE_VERSION = 3
MAGIC = f"CODEX-HELPER-{RESOURCE_VERSION}\n".encode("ascii")
CAPACITY = 4096
ID = 501


def inspect(path, arch, public_key):
    data = path.read_bytes()

    def u16(offset):
        return struct.unpack_from("<H", data, offset)[0]

    def u32(offset):
        return struct.unpack_from("<I", data, offset)[0]

    pe = u32(60)
    opt = pe + 24
    machine = {"x64": 0x8664, "arm64": 0xAA64}[arch]
    if data[pe:pe + 4] != b"PE\0\0" or u16(pe + 4) != machine or u16(opt) != 0x20B or u32(opt + 148):
        raise ValueError("expected unsigned PE32+ for " + arch)
    sections = opt + u16(pe + 20)

    def file_offset(rva):
        for index in range(u16(pe + 6)):
            section = sections + index * 40
            relative = rva - u32(section + 12)
            if 0 <= relative < u32(section + 16):
                return u32(section + 20) + relative
        raise ValueError("bad resource RVA")

    root = file_offset(u32(opt + 128))

    def child(base, wanted, directory):
        count = u16(base + 12) + u16(base + 14)
        entries = [base + 16 + i * 8 for i in range(count)]
        targets = [u32(e + 4) for e in entries if wanted is None or u32(e) == wanted]
        if len(targets) != 1 or bool(targets[0] & 0x80000000) != directory:
            raise ValueError("missing or ambiguous RCDATA entry")
        return root + (targets[0] & 0x7FFFFFFF)

    entry = child(child(child(root, 10, True), ID, True), None, False)
    offset = file_offset(u32(entry))
    if u32(entry + 4) != CAPACITY or data[offset:offset + CAPACITY] != MAGIC.ljust(CAPACITY, b"\0"):
        raise ValueError("invalid blank bootstrap resource")
    if public_key not in data[:offset] and public_key not in data[offset + CAPACITY:]:
        raise ValueError("missing compiled Ed25519 public key for " + arch)
    return {"name": path.name, "sha256": hashlib.sha256(data).hexdigest(), "size": len(data), "offset": offset}


if __name__ == "__main__":
    version = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf8"))["package"]["version"]
    if os.getenv("GITHUB_EVENT_NAME") == "push" or os.getenv("GITHUB_REF_TYPE") == "tag":
        if os.environ["GITHUB_REF_NAME"] != "v" + version:
            raise ValueError("tag must match Cargo.toml")
    public_key = base64.b64decode(os.environ["CODEX_HELPER_PUBLIC_KEY"], validate=True)
    if len(public_key) != 32 or not any(public_key):
        raise ValueError("invalid Ed25519 public key")
    assets = {arch: inspect(Path(f"dist/ChatGPTHelper-{arch}.exe"), arch, public_key) for arch in ("x64", "arm64")}
    manifest = dict(version=version, resource_version=RESOURCE_VERSION, resource_id=ID, capacity=CAPACITY,
                    ed25519_public_key=base64.b64encode(public_key).decode("ascii"), assets=assets)
    raw = json.dumps(manifest, indent=2).encode()
    Path("dist/manifest.json").write_bytes(raw)
    print("CODEX_HELPER_MANIFEST_SHA256=" + hashlib.sha256(raw).hexdigest())
