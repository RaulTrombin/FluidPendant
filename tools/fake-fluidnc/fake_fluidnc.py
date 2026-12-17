#!/usr/bin/env python3
"""fake-fluidnc — a host emulator of a FluidNC controller for pendant tests.

Speaks the same wire formats as FluidNC v4.1.1 (Report.cpp, FileCommands.cpp,
WebUIServer.cpp):
  * telnet (default :2424): banner, realtime bytes ? ! ~ 0x18 0x85 0x90-0x9D,
    $I, $H, $X, $J=, G0/G1 (G90/G91), $SD/List, $Files/ListGCode=, $SD/Run=,
    $SD/Status, $Report/Interval=, $Macros/Run=, ok / error:N / ALARM:N.
    Only --max-clients telnet sessions at a time (default 1, extra ones are
    refused after the banner like a busy board).
  * HTTP (default :8088): /command?plain=, /upload?path=, /files?path=,
    plus test hooks: /fake/alarm?code=2, /fake/door, /fake/error?code=20,
    /fake/state (JSON).
  * mDNS (optional --mdns): answers _http._tcp.local / <name>.local queries.

No dependencies beyond the Python 3 standard library.
Every received line and realtime byte is logged, with motion flagged.
"""
import argparse
import asyncio
import json
import socket
import struct
import time
import urllib.parse

VERSION = "v4.1.1"

FILES = {
    "/": [("jobs", -1), ("logo_engrave.gcode", 182_340), ("test square.nc", 2_048), ("big_cut.gcode", 5_400_000)],
    "/jobs": [("2024", -1), ("coaster.nc", 44_000), ("sign, v2.gcode", 99_000)],
    "/jobs/2024": [("old.nc", 1_000)],
}
for i in range(40):
    FILES["/jobs"].append((f"batch_{i:02}.nc", 1000 + i * 37))


def log(*a):
    print(time.strftime("%H:%M:%S"), *a, flush=True)


class Machine:
    def __init__(self, args):
        self.args = args
        self.state = "Idle" if not args.start_alarm else "Alarm"
        self.pos = [0.0, 0.0, 0.0]
        self.wco = [-10.0, -5.0, 0.0]
        self.target = None  # (pos, feed mm/min)
        self.feed = 0.0
        self.spindle = 0
        self.ov = [100, 100, 100]
        self.job = None  # dict(path, size, pct, start)
        self.hold = False
        self.door = False
        self.home_until = 0.0
        self.clients = set()
        self.absolute = True
        self.report_ctr = 0

    # ---- reporting ------------------------------------------------------
    def state_name(self):
        if self.door:
            return "Door:1"
        if self.hold and self.state in ("Run", "Jog", "Hold"):
            return "Hold:0"
        return self.state

    def status(self):
        p = ",".join(f"{v:.3f}" for v in self.pos)
        s = f"<{self.state_name()}|MPos:{p}|FS:{self.feed:.0f},{self.spindle}"
        self.report_ctr += 1
        if self.report_ctr % 10 == 1:
            s += "|WCO:" + ",".join(f"{v:.3f}" for v in self.wco)
        if self.report_ctr % 10 == 2:
            s += f"|Ov:{self.ov[0]},{self.ov[1]},{self.ov[2]}"
            if self.spindle:
                s += "|A:S"
        if self.job:
            if self.job["pct"] is None:
                s += "|SD: "
            else:
                s += f"|SD:{self.job['pct']:.2f},/sd{self.job['path']}"
        return s + ">"

    def broadcast(self, line):
        for w in list(self.clients):
            try:
                w.write((line + "\r\n").encode())
            except Exception:
                pass

    # ---- simulation tick --------------------------------------------------
    def tick(self, dt):
        if self.state == "Home" and time.time() >= self.home_until:
            self.pos = [0.0, 0.0, 0.0]
            self.state = "Idle"
            self.feed = 0
        if self.hold or self.door:
            self.feed = 0
            if self.state in ("Run", "Jog"):
                self.state = "Hold"
            return
        if self.state == "Hold":
            self.state = "Run" if self.job else ("Jog" if self.target else "Idle")
        if self.target:
            tgt, f = self.target
            step = f * self.ov[0] / 100 / 60 * dt
            d = [t - p for t, p in zip(tgt, self.pos)]
            dist = sum(x * x for x in d) ** 0.5
            if dist <= step:
                self.pos = list(tgt)
                self.target = None
                self.feed = 0
                if self.state == "Jog":
                    self.state = "Idle"
            else:
                self.pos = [p + x / dist * step for p, x in zip(self.pos, d)]
                self.feed = f * self.ov[0] / 100
        if self.job and self.state == "Run":
            j = self.job
            if j["pct"] is None:
                j["pct"] = 0.0
            else:
                j["pct"] += 100.0 * dt * self.ov[0] / 100 / self.args.job_seconds
            # Wander around the bed while "cutting".
            t = time.time()
            self.pos = [200 + 100 * __import__("math").sin(t / 3), 200 + 80 * __import__("math").cos(t / 4), 0.0]
            self.feed = 3000 * self.ov[0] / 100
            self.spindle = 600 * self.ov[2] // 100
            if j["pct"] >= 100.0:
                log("JOB DONE", j["path"])
                self.job = None
                self.state = "Idle"
                self.feed = 0
                self.spindle = 0
                self.broadcast("[MSG:INFO: " + j["path"] + " file job succeeded]")

    def alarm(self, code):
        self.state = "Alarm"
        self.job = None
        self.target = None
        self.feed = 0
        self.spindle = 0
        self.broadcast(f"ALARM:{code}")

    # ---- realtime -----------------------------------------------------------
    def realtime(self, b):
        names = {0x3F: "?", 0x21: "! FEED HOLD", 0x7E: "~ CYCLE START", 0x18: "^X SOFT RESET", 0x85: "JOG CANCEL"}
        if b != 0x3F:
            log("RT", names.get(b, hex(b)))
        if b == 0x21:
            if self.state in ("Run", "Jog", "Home"):
                self.hold = True
        elif b == 0x7E:
            self.hold = False
            self.door = False
        elif b == 0x18:
            was_moving = self.state in ("Run", "Jog", "Home", "Hold")
            self.job = None
            self.target = None
            self.hold = False
            self.feed = 0
            self.spindle = 0
            self.state = "Alarm" if was_moving else self.state
            self.broadcast(f"Grbl 4.0 [FluidNC {VERSION} (fake-wifi) '$' for help]")
            if was_moving:
                self.broadcast("ALARM:3")
        elif b == 0x85:
            if self.state == "Jog":
                self.target = None
                self.feed = 0
                self.state = "Idle"
        elif 0x90 <= b <= 0x9D:
            o = self.ov
            m = {0x90: (0, None), 0x91: (0, 10), 0x92: (0, -10), 0x93: (0, 1), 0x94: (0, -1),
                 0x95: (1, 100), 0x96: (1, 50), 0x97: (1, 25),
                 0x99: (2, None), 0x9A: (2, 10), 0x9B: (2, -10), 0x9C: (2, 1), 0x9D: (2, -1)}
            if b in m:
                i, v = m[b]
                if i == 1:
                    o[1] = v
                elif v is None:
                    o[i] = 100
                else:
                    o[i] = max(10, min(200, o[i] + v))
            self.report_ctr = 1  # force Ov next report

    # ---- line commands ----------------------------------------------------
    def command(self, line):
        """Returns list of reply lines (ending with ok / error)."""
        l = line.strip()
        u = l.upper()
        motion = u.startswith(("$H", "$J=", "$SD/RUN", "G0", "G1", "G2", "G3", "G28", "G30", "M3", "M4")) or (
            u and u[0] in "XYZ")
        log("LINE", repr(l), "<<< MOTION/LASER" if motion else "")
        if not l:
            return ["ok"]  # real FluidNC answers an empty line with ok
        locked = self.state == "Alarm"
        if u in ("$I",):
            return [f"[VER:4.0 FluidNC {VERSION} (fake-wifi) :{self.args.name}]",
                    "[OPT:PHS]", f"[MSG: Machine: {self.args.name}]", "[MSG: Mode=STA:IP=127.0.0.1]", "ok"]
        if u == "$X":
            if self.state == "Alarm":
                self.state = "Idle"
                return ["[MSG:Caution: Unlocked]", "ok"]
            return ["ok"]
        if u == "$H":
            if self.state not in ("Idle", "Alarm"):
                return ["error:8"]
            self.state = "Home"
            self.home_until = time.time() + 2.5
            return ["ok"]
        if u.startswith("$REPORT/INTERVAL="):
            try:
                self.args.interval_ms = int(l.split("=", 1)[1])
            except ValueError:
                return ["error:3"]
            return ["ok"]
        if u.startswith("$J="):
            if locked:
                return ["error:9"]
            if self.state not in ("Idle", "Jog"):
                return ["error:8"]
            words = parse_words(l[3:])
            if "S" in words or "M" in words:
                return ["error:16"]
            f = words.get("F")
            if f is None:
                return ["error:22"]
            rel = "G91" in l.upper()
            tgt = list(self.pos)
            for i, a in enumerate("XYZ"):
                if a in words:
                    tgt[i] = tgt[i] + words[a] if rel else words[a] + self.wco[i] * 0
            if not (0 <= tgt[0] <= 400 and 0 <= tgt[1] <= 400):
                return ["error:15"]  # soft limits, 400x400 bed
            self.target = (tgt, f)
            self.state = "Jog"
            return ["ok"]
        if u.startswith(("G0", "G1", "G90", "G91")):
            if locked:
                return ["error:9"]
            words = parse_words(l)
            if "G90" in u:
                self.absolute = True
            if "G91" in u:
                self.absolute = False
            tgt = list(self.pos)
            moved = False
            for i, a in enumerate("XYZ"):
                if a in words:
                    moved = True
                    # G90 coordinates are work coordinates: MPos = WPos + WCO.
                    tgt[i] = words[a] + self.wco[i] if self.absolute else tgt[i] + words[a]
            if moved:
                self.target = (tgt, 6000 if "G0" in u else words.get("F", 1000))
                self.state = "Jog"  # close enough for a pendant test
            return ["ok"]
        if u.startswith("$SD/LIST"):
            out = []
            def walk(d, depth):
                for n, s in FILES.get(d, []):
                    if s < 0:
                        out.append("[DIR:" + " " * depth + n + "]")
                        walk((d.rstrip("/") + "/" + n), depth + 1)
                    else:
                        out.append("[FILE: " + " " * depth + n + f"|SIZE:{s}]")
            walk("/", 0)
            return out + ["[/sd Free:7.20 GB Used:12.00 MB Total:7.21 GB]", "ok"]
        if u.startswith("$FILES/LISTGCODE"):
            path = l.split("=", 1)[1] if "=" in l else "/"
            path = "/" + path.strip("/") if path.strip("/") else "/"
            body = {"files": [{"name": n, "size": s} for n, s in FILES.get(path, [])], "path": path}
            if path not in FILES:
                body["error"] = "Bad path"
            js = json.dumps(body, separators=(",", ":"))
            return ["[JSON:" + js[i:i + 120] + "]" for i in range(0, len(js), 120)] + ["ok"]
        if u.startswith("$SD/RUN="):
            path = l.split("=", 1)[1].strip()
            if self.state != "Idle":
                return ["error:8"]
            d, _, n = ("/" + path.strip("/")).rpartition("/")
            d = d or "/"
            match = [s for nn, s in FILES.get(d, []) if nn == n and s >= 0]
            if not match:
                return ["error:65"]
            self.job = {"path": "/" + path.strip("/"), "pct": None, "start": time.time()}
            self.state = "Run"
            return ["ok"]
        if u.startswith("$SD/STATUS"):
            if self.job:
                return [f"[MSG:SD:{self.job['pct'] or 0:.2f},/sd{self.job['path']}]", "ok"]
            return ["[MSG:No SD job running]", "ok"]
        if u.startswith("$MACROS/RUN="):
            return ["ok"]
        if u.startswith("$"):
            return ["ok"]
        if u.startswith(("M3", "M4")):
            return ["ok"]  # the pendant must never send these; the log flags it
        return ["ok"]


def parse_words(s):
    import re
    out = {}
    for letter, num in re.findall(r"([A-Za-z])\s*(-?[0-9.]+)", s):
        L = letter.upper()
        if L == "G":
            continue
        try:
            out[L] = float(num)
        except ValueError:
            pass
    return out


async def telnet_client(m, reader, writer):
    peer = writer.get_extra_info("peername")
    # A real DLC32 on FluidNC v4.1.1 sends no banner on telnet connect.
    if m.args.banner:
        writer.write(f"\r\nGrbl 4.0 [FluidNC {VERSION} (fake-wifi) '$' for help]\r\n".encode())
    if len(m.clients) >= m.args.max_clients:
        log("telnet REFUSED (busy)", peer)
        await writer.drain()
        writer.close()
        return
    log("telnet connect", peer)
    m.clients.add(writer)
    buf = b""

    async def auto_report():
        while True:
            iv = m.args.interval_ms
            await asyncio.sleep(iv / 1000 if iv > 0 else 0.5)
            if iv > 0:
                writer.write((m.status() + "\r\n").encode())

    rep = asyncio.create_task(auto_report())
    try:
        while True:
            data = await reader.read(512)
            if not data:
                break
            for b in data:
                if b in (0x3F, 0x21, 0x7E, 0x18) or b >= 0x80:
                    m.realtime(b)
                    if b == 0x3F:
                        writer.write((m.status() + "\r\n").encode())
                elif b in (0x0A, 0x0D):
                    if buf:
                        for r in m.command(buf.decode(errors="replace")):
                            writer.write((r + "\r\n").encode())
                        buf = b""
                else:
                    buf += bytes([b])
            await writer.drain()
    except (ConnectionResetError, BrokenPipeError):
        pass
    finally:
        rep.cancel()
        m.clients.discard(writer)
        log("telnet disconnect", peer)
        writer.close()


async def http_client(m, reader, writer):
    try:
        req = await asyncio.wait_for(reader.readuntil(b"\r\n\r\n"), 5)
    except Exception:
        writer.close()
        return
    first = req.split(b"\r\n", 1)[0].decode(errors="replace")
    try:
        method, target, _ = first.split(" ", 2)
    except ValueError:
        writer.close()
        return
    u = urllib.parse.urlsplit(target)
    q = urllib.parse.parse_qs(u.query)
    log("HTTP", method, target)
    status, ctype, body = 200, "text/plain", ""
    if u.path == "/command":
        cmd = q.get("plain", q.get("commandText", [""]))[0]
        body = "\n".join(m.command(cmd)) + "\n"
    elif u.path in ("/upload", "/files"):
        path = q.get("path", ["/"])[0]
        path = "/" + path.strip("/") if path.strip("/") else "/"
        files = [{"name": n, "shortname": n, "size": s, "datetime": ""} for n, s in FILES.get(path, [])]
        body = json.dumps({"files": files, "path": path, "total": "7.21 GB", "used": "12.00 MB",
                           "occupation": 0, "status": "Ok" if path in FILES else "Bad path"})
        ctype = "application/json"
    elif u.path == "/fake/alarm":
        m.alarm(int(q.get("code", ["1"])[0]))
        body = "alarm\n"
    elif u.path == "/fake/error":
        m.broadcast("error:" + q.get("code", ["20"])[0])
        body = "error\n"
    elif u.path == "/fake/door":
        m.door = not m.door
        body = f"door={m.door}\n"
    elif u.path == "/fake/state":
        body = json.dumps({"state": m.state_name(), "pos": m.pos, "job": m.job, "ov": m.ov})
        ctype = "application/json"
    elif u.path == "/":
        body = "<html><body>fake FluidNC</body></html>"
        ctype = "text/html"
    else:
        status, body = 404, "not found"
    data = body.encode()
    writer.write(f"HTTP/1.1 {status} OK\r\nContent-Type: {ctype}\r\nContent-Length: {len(data)}\r\nConnection: close\r\n\r\n".encode() + data)
    await writer.drain()
    writer.close()


class Mdns(asyncio.DatagramProtocol):
    """Tiny mDNS responder: PTR _http._tcp.local -> <name>._http._tcp.local, SRV, A."""

    def __init__(self, host, ip, http_port):
        self.host, self.ip, self.port = host, ip, http_port

    def connection_made(self, t):
        self.t = t

    @staticmethod
    def enc(name):
        return b"".join(bytes([len(p)]) + p.encode() for p in name.split(".") if p) + b"\0"

    @staticmethod
    def qname(d, o):
        parts = []
        while d[o]:
            if d[o] & 0xC0:
                return ".".join(parts), o + 2
            parts.append(d[o + 1:o + 1 + d[o]].decode(errors="replace"))
            o += 1 + d[o]
        return ".".join(parts), o + 1

    def datagram_received(self, d, addr):
        if len(d) < 12 or d[2] & 0x80:
            return
        qd = struct.unpack(">H", d[4:6])[0]
        o = 12
        want = False
        for _ in range(qd):
            try:
                n, o = self.qname(d, o)
            except IndexError:
                return
            o += 4
            if n.lower() in ("_http._tcp.local", f"{self.host}.local".lower()):
                want = True
        if not want:
            return
        inst = f"{self.host}._http._tcp.local"
        tgt = f"{self.host}.local"
        rr = []
        rr.append(self.enc("_http._tcp.local") + struct.pack(">HHIH", 12, 1, 120, len(self.enc(inst))) + self.enc(inst))
        srv = struct.pack(">HHH", 0, 0, self.port) + self.enc(tgt)
        rr.append(self.enc(inst) + struct.pack(">HHIH", 33, 0x8001, 120, len(srv)) + srv)
        rr.append(self.enc(tgt) + struct.pack(">HHIH", 1, 0x8001, 120, 4) + socket.inet_aton(self.ip))
        pkt = struct.pack(">HHHHHH", 0, 0x8400, 0, len(rr), 0, 0) + b"".join(rr)
        self.t.sendto(pkt, ("224.0.0.251", 5353))
        if addr[1] != 5353:
            self.t.sendto(pkt, addr)
        log("mDNS answered", addr[0])


def local_ip():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        s.connect(("10.255.255.255", 1))
        return s.getsockname()[0]
    finally:
        s.close()


async def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--telnet-port", type=int, default=2424)
    ap.add_argument("--http-port", type=int, default=8088)
    ap.add_argument("--name", default="fakenc")
    ap.add_argument("--max-clients", type=int, default=1)
    ap.add_argument("--job-seconds", type=float, default=120, help="duration of a simulated job")
    ap.add_argument("--interval-ms", type=int, default=0, help="initial auto-report interval")
    ap.add_argument("--start-alarm", action="store_true", help="boot in Alarm (homing required)")
    ap.add_argument("--mdns", action="store_true", help="answer mDNS _http._tcp queries")
    ap.add_argument("--banner", action="store_true", help="send a Grbl banner on connect (real v4.1.1 does not)")
    args = ap.parse_args()
    m = Machine(args)
    await asyncio.start_server(lambda r, w: telnet_client(m, r, w), "0.0.0.0", args.telnet_port)
    await asyncio.start_server(lambda r, w: http_client(m, r, w), "0.0.0.0", args.http_port)
    if args.mdns:
        sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        if hasattr(socket, "SO_REUSEPORT"):
            sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
        sock.bind(("", 5353))
        mreq = struct.pack("4s4s", socket.inet_aton("224.0.0.251"), socket.inet_aton("0.0.0.0"))
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP, mreq)
        await asyncio.get_running_loop().create_datagram_endpoint(
            lambda: Mdns(args.name, local_ip(), args.http_port), sock=sock)
    log(f"fake FluidNC {VERSION} '{args.name}': telnet :{args.telnet_port}  http :{args.http_port}  ip {local_ip()}")
    last = time.time()
    while True:
        await asyncio.sleep(0.05)
        now = time.time()
        m.tick(now - last)
        last = now


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
