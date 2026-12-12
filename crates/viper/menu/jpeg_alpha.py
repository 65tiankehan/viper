"""Gives the SWF's JPEG image an alpha channel: turns its DefineBitsJPEG2 tag (what Haxe makes for an
@:bitmap JPEG) into DefineBitsJPEG3 with the given zlib-compressed alpha (one byte per pixel, rows
top to bottom). Rewrites the SWF in place. Usage: python3 jpeg_alpha.py menu.swf banner.alpha.z"""
import sys
import zlib


def tags(d, header_end):
    o = header_end
    while o < len(d):
        start = o
        h = int.from_bytes(d[o:o + 2], "little")
        code, length = h >> 6, h & 63
        o += 2
        if length == 63:
            length = int.from_bytes(d[o:o + 4], "little")
            o += 4
        yield code, d[o:o + length], d[start:o + length]
        o += length
        if code == 0:
            break


def long_tag(code, body):
    return (code << 6 | 63).to_bytes(2, "little") + len(body).to_bytes(4, "little") + body


def main(swf, alpha_file):
    d = open(swf, "rb").read()
    if d[:3] != b"FWS":
        sys.exit("expected an uncompressed SWF (FWS)")
    alpha = open(alpha_file, "rb").read()
    zlib.decompress(alpha)  # must be valid zlib
    nbits = d[8] >> 3
    header_end = 8 + (5 + 4 * nbits + 7) // 8 + 4
    out, done = [], 0
    for code, body, raw in tags(d, header_end):
        if code == 21:  # DefineBitsJPEG2 -> DefineBitsJPEG3
            jpeg = body[2:]
            out.append(long_tag(35, body[:2] + len(jpeg).to_bytes(4, "little") + jpeg + alpha))
            done += 1
        else:
            out.append(raw)
    if done != 1:
        sys.exit(f"expected one JPEG image, found {done}")
    body = d[8:header_end] + b"".join(out)
    open(swf, "wb").write(d[:4] + (8 + len(body)).to_bytes(4, "little") + body)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
