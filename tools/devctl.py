#!/usr/bin/env python3
"""Device control for the M5StickC Plus2 over USB serial.

Resets the board (unless --no-reset), shows ROM/bootloader text and the
defmt log (decoded with `defmt-print`), optionally types debug-console keys,
and rebuilds `SHOT` screenshots from the log into PNG files.

  tools/devctl.py <elf> [--seconds N] [--no-reset]
                  [--keys "w3000 a w500 b s"]   # wNNN = wait ms, others sent as-is
                                                # ?Text: stop the remaining keys unless the
                                                # last `screen ->` line contains Text (spaces ignored)
                  [--shots DIR]

`espflash monitor` cannot attach on this board, hence this tool.
"""
import argparse, os, re, subprocess, sys, threading, time
import serial

ap = argparse.ArgumentParser()
ap.add_argument("elf")
ap.add_argument("--seconds", type=float, default=0, help="0 = forever")
ap.add_argument("--no-reset", action="store_true")
ap.add_argument("--keys", default="")
ap.add_argument("--shots", default="target/device-shots")
ap.add_argument("--quiet", action="store_true", help="only print INFO/WARN/ERROR lines")
ap.add_argument("--port", default=os.environ.get("FLUIDPENDANT_PORT", "/dev/ttyACM0"),
                help="serial port (default: $FLUIDPENDANT_PORT or /dev/ttyACM0)")
a = ap.parse_args()

dp = subprocess.Popen(["defmt-print", "-e", a.elf], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                      stderr=subprocess.STDOUT)
shot = {"data": None, "n": 0}
last_screen = {"line": ""}
os.makedirs(a.shots, exist_ok=True)

def save_png(data, path):
    from PIL import Image
    W, H = 135, 240
    px = []
    for i in range(0, len(data) - 2, 3):
        n, hi, lo = data[i], data[i + 1], data[i + 2]
        c = (hi << 8) | lo
        r, g, b = (c >> 11) & 31, (c >> 5) & 63, c & 31
        px += [((r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2))] * n
    if len(px) < W * H:
        px += [(255, 0, 255)] * (W * H - len(px))
    im = Image.new("RGB", (W, H))
    im.putdata(px[:W * H])
    im.resize((W * 2, H * 2), Image.NEAREST).save(path)

def reader():
    for raw in dp.stdout:
        line = raw.decode("utf-8", "replace").rstrip()
        if "screen ->" in line:
            last_screen["line"] = line
        if "SHOT begin" in line:
            shot["data"] = []
            continue
        if "SHOT end" in line and shot["data"] is not None:
            shot["n"] += 1
            path = os.path.join(a.shots, f"shot_{int(time.time())}_{shot['n']:02}.png")
            save_png(shot["data"], path)
            print(f"[devctl] screenshot -> {path}", flush=True)
            shot["data"] = None
            continue
        m = re.search(r"SHOT \d+ \[([0-9, ]*)\]", line)
        if m and shot["data"] is not None:
            shot["data"] += [int(x) for x in m.group(1).split(",") if x.strip()]
            continue
        if a.quiet and not re.search(r"INFO|WARN|ERROR", line):
            continue
        print(line, flush=True)

threading.Thread(target=reader, daemon=True).start()
s = serial.Serial(a.port, 115200, timeout=0.05)
if not a.no_reset:
    s.dtr = False; s.rts = True; time.sleep(0.1); s.rts = False

keys = a.keys.split()
next_key_t = time.time() + 0.5
defmt_mode, prev, text = False, None, bytearray()
end = time.time() + a.seconds if a.seconds else None
try:
    while end is None or time.time() < end:
        out = bytearray()
        for b in s.read(4096):
            if not defmt_mode:
                if prev == 0xFF and b == 0x00:
                    defmt_mode = True
                    if text[-1:] == b"\xff": del text[-1]
                    sys.stdout.write(text.decode("utf-8", "replace")); text.clear()
                else:
                    text.append(b)
                    if b == 0x0A:
                        if not a.quiet:
                            sys.stdout.write(text.decode("utf-8", "replace"))
                        text.clear()
            elif prev == 0xFF and b == 0x00:
                if out: out.pop()
                b = None
            else:
                out.append(b)
            prev = b
        if out:
            dp.stdin.write(bytes(out))
            dp.stdin.flush()
        if keys and time.time() >= next_key_t:
            k = keys.pop(0)
            if k.startswith("?") and len(k) > 1:
                seen = last_screen["line"].replace(" ", "")
                if k[1:].replace(" ", "") in seen:
                    print(f"[devctl] guard ok: {k[1:]}", flush=True)
                else:
                    print(f"[devctl] guard FAILED: wanted {k[1:]!r}, screen is {last_screen['line']!r}; "
                          f"dropping {len(keys)} remaining keys", flush=True)
                    keys.clear()
                continue
            if k.startswith("w") and k[1:].isdigit():
                next_key_t = time.time() + int(k[1:]) / 1000
            else:
                print(f"[devctl] key {k}", flush=True)
                s.write((k + "\n").encode() if k.startswith("@") else k.encode())
                next_key_t = time.time() + 0.3
except KeyboardInterrupt:
    pass
finally:
    time.sleep(0.5)
    dp.stdin.close()
    dp.wait(timeout=5)
