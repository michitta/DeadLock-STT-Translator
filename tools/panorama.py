import io
import struct
import zlib

VPK_SIGNATURE = 0x55AA1234
INLINE_ARCHIVE = 0x7FFF
ENTRY_END = 0xFFFF
HEADER = struct.Struct("<III")
ENTRY = struct.Struct("<IHHIIH")
RESOURCES = (
    ("vjs_c", "panorama/scripts", ("dlt_chat",)),
    ("vxml_c", "panorama/layout", ("chat",)),
    ("vcss_c", "panorama/styles", ("dlt_chat", "dlt_toast", "dlt_native_bubble")),
)


def read_name(tree: io.BytesIO) -> str:
    name = bytearray()
    while True:
        value = tree.read(1)
        if not value:
            raise ValueError("Truncated VPK directory")
        if value == b"\0":
            return name.decode("utf-8")
        name.extend(value)


def read_resources(archive: bytes) -> dict[str, bytes]:
    signature, version, tree_size = HEADER.unpack_from(archive)
    if signature != VPK_SIGNATURE or version != 2:
        raise ValueError("Expected a VPK v2 input")
    data_start = 28 + tree_size
    tree = io.BytesIO(archive[28:data_start])
    resources = {}
    while extension := read_name(tree):
        while folder := read_name(tree):
            while stem := read_name(tree):
                name = f"{folder}/{stem}.{extension}"
                crc, preload, index, offset, length, end = ENTRY.unpack(tree.read(ENTRY.size))
                if index != INLINE_ARCHIVE or end != ENTRY_END or name in resources:
                    raise ValueError(f"Invalid VPK entry: {name}")
                start = data_start + offset
                data = tree.read(preload) + archive[start:start + length]
                if len(data) != preload + length or zlib.crc32(data) != crc:
                    raise ValueError(f"Corrupt VPK resource: {name}")
                resources[name] = data
    return resources


def replace_script(resource: bytes, script: bytes) -> bytes:
    offset, length = struct.unpack_from("<II", resource, 32)
    start = 32 + offset
    if resource[28:32] != b"DATA" or start != 816 or start + length != len(resource):
        raise ValueError("Unexpected Panorama script layout")
    header = bytearray(resource[:start])
    struct.pack_into("<I", header, 0, len(header) + len(script))
    struct.pack_into("<I", header, 36, len(script))
    return bytes(header) + script


def build_template(archive: bytes, script: bytes) -> bytes:
    marker = b"X" * 64
    if script.count(marker) != 1 or b"https://localhost:17869/v3/" + marker + b"/" not in script:
        raise ValueError("Expected one unpaired VC3 endpoint in team.js")
    resources = read_resources(archive)
    tree = bytearray()
    data = bytearray()
    for extension, folder, stems in RESOURCES:
        tree.extend(f"{extension}\0{folder}\0".encode())
        for stem in stems:
            resource = resources[f"{folder}/{stem}.{extension}"]
            if extension == "vjs_c":
                resource = replace_script(resource, script)
            tree.extend(stem.encode() + b"\0")
            tree.extend(ENTRY.pack(zlib.crc32(resource), 0, INLINE_ARCHIVE, len(data), len(resource), ENTRY_END))
            data.extend(resource)
        tree.extend(b"\0\0")
    tree.append(0)
    return HEADER.pack(VPK_SIGNATURE, 1, len(tree)) + tree + data
