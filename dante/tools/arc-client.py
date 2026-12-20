#!/usr/bin/env python3
"""arc-client: a controller's checks against one device, from the facts.

Written from docs/protocol-facts.md sections 3 and 7 alone, separately from
the Rust codecs, so that a misreading shared by our encoder and decoder
cannot hide. Python 3 standard library only.

    arc-client.py LOCAL_IP DEVICE_IP [--write] [--source CH@DEV | --source-from IP]
                  [--latency US] [--multicast CH,CH... [--flow N]] [--delete-multicast N]

Reads the device's name, counts, info, tx pages, tx names, rx pages and
properties over ARC (UDP 4440), its control address over the cmc port (8800),
and waits for its heartbeat (224.0.0.233:8708). With --write it also
subscribes rx 1 to a source (--source, or the first tx channel of the device
at --source-from; default 01@nobody), renames tx 1 and rx 1, checks the pages
and the change notices (224.0.0.231:8702), and puts everything back. With
--latency it sets the device's latency (0x1101, as Dante Controller does) and
reads it back from the properties; it leaves it set. With --multicast it makes
a multicast transmit flow of those transmit channels (number --flow, default
64), as Dante Controller does, and prints its group and port; it leaves it
there. --delete-multicast deletes one.

Prints PASS / FAIL / INFO lines; exits 1 if anything failed.
"""
import argparse
import select
import socket
import struct
import sys
import time

ARC_PORT, CMC_PORT = 4440, 8800
HEARTBEAT = ('224.0.0.233', 8708)
NOTICES = ('224.0.0.231', 8702)
PROTOCOL = 0x27FF
# Dante Controller's multicast flow requests to a device like ours.
FLOW_PROTOCOL = 0x2729
SUCCESS, MORE = 0x0001, 0x8112

failures = 0


def report(ok, label, detail=''):
    global failures
    if not ok:
        failures += 1
    print(f"{'PASS' if ok else 'FAIL'} {label}{': ' + detail if detail else ''}")
    return ok


def info(label, detail):
    print(f'INFO {label}: {detail}')


def u16(b, at):
    return struct.unpack_from('>H', b, at)[0]


def u32(b, at):
    return struct.unpack_from('>I', b, at)[0]


def text(b, pointer, minimum=12):
    """A NUL-terminated string at a pointer from the start of the packet."""
    if pointer == 0:
        return None
    if pointer < minimum or pointer >= len(b):
        raise ValueError(f'pointer {pointer} outside {minimum}..{len(b)}')
    end = b.index(0, pointer)
    return b[pointer:end].decode('ascii')


class Arc:
    """ARC requests (section 3): 10-byte header, the reply echoes it."""

    def __init__(self, local, device, port):
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.bind((local, 0))
        self.to = (device, port)
        self.seq = 0x5100

    def call(self, opcode, body=b'', tries=3, wait=0.5, protocol=PROTOCOL):
        """Sends a request: the header, the result word 0, then `body`.
        Returns the reply, or None when nothing came back."""
        self.seq = (self.seq + 1) & 0xFFFF
        packet = struct.pack('>HHHHH', protocol, 10 + len(body), self.seq, opcode, 0) + body
        for _ in range(tries):
            self.sock.sendto(packet, self.to)
            end = time.time() + wait
            while time.time() < end:
                r, _, _ = select.select([self.sock], [], [], max(0, end - time.time()))
                if not r:
                    break
                data, peer = self.sock.recvfrom(9000)
                if peer != self.to or len(data) < 10:
                    continue
                if u16(data, 4) == self.seq and u16(data, 6) == opcode:
                    return data
        return None

    def range_request(self, opcode, first, last):
        return self.call(opcode, bytes([0, 1]) + struct.pack('>HH', first, last))


def header_ok(reply, length_check=True, protocol=PROTOCOL):
    return (reply is not None and len(reply) >= 10 and u16(reply, 0) == protocol
            and (not length_check or u16(reply, 2) == len(reply)))


def pages(arc, opcode, count, parse):
    """Every record of a paged table, asking from the next channel on."""
    records, first = [], 1
    for _ in range(200):
        reply = arc.range_request(opcode, first, 0)
        if not header_ok(reply):
            raise ValueError(f'no valid reply to {opcode:#06x} from channel {first}')
        result = u16(reply, 8)
        if result not in (SUCCESS, MORE):
            raise ValueError(f'result {result:#06x}')
        capacity, filled = reply[10], reply[11]
        if filled > capacity:
            raise ValueError(f'count {filled} > capacity {capacity}')
        got = parse(reply, filled)
        if not got:
            break
        records += got
        first = got[-1][0] + 1
        if result != MORE or first > count:
            break
    return records


# Pointers must not point into the record table (section 3, Pages).
def tx_records(reply, filled):
    """0x2000: 8-byte records: number, flags, format pointer, name pointer."""
    out, heap = [], 12 + 8 * reply[10]
    for i in range(filled):
        row = 12 + 8 * i
        out.append((u16(reply, row), u16(reply, row + 2), text(reply, u16(reply, row + 6), heap)))
    return out


def tx_name_records(reply, filled):
    """0x2010: 6-byte records at a 6-byte stride: (unused), number, pointer."""
    out, heap = [], 12 + 6 * filled
    for i in range(filled):
        row = 12 + 6 * i
        out.append((u16(reply, row + 2), text(reply, u16(reply, row + 4), heap)))
    return out


def rx_records(reply, filled):
    """0x3000: 20-byte records."""
    out, heap = [], 12 + 20 * reply[10]
    for i in range(filled):
        row = 12 + 20 * i
        out.append((
            u16(reply, row),
            text(reply, u16(reply, row + 10), heap),
            text(reply, u16(reply, row + 6), heap),
            text(reply, u16(reply, row + 8), heap),
            u16(reply, row + 14),
        ))
    return out


class Listener:
    """Joins a multicast group on the local interface."""

    def __init__(self, local, group):
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(('', group[1]))
        mreq = socket.inet_aton(group[0]) + socket.inet_aton(local)
        self.sock.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP, mreq)

    def collect(self, source, wait):
        out, end = [], time.time() + wait
        while True:
            left = end - time.time()
            if left <= 0:
                return out
            r, _, _ = select.select([self.sock], [], [], left)
            if r:
                data, peer = self.sock.recvfrom(9000)
                if peer[0] == source:
                    out.append(data)


def control_address(local, device, port):
    """cmc 0x1001 (section 7): returns (reply, from 8800?) or (None, None)."""
    request = struct.pack('>HHHHHH', 0x1200, 20, 0x0101, 0x1001, 0, 7) + bytes.fromhex('0123456789abcdef')
    for fixed in (False, True):
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            s.bind((local, CMC_PORT if fixed else 0))
        except OSError:
            continue
        s.sendto(request, (device, port))
        r, _, _ = select.select([s], [], [], 0.6)
        if r:
            return s.recvfrom(9000)[0], fixed
    return None, None


def read_all(arc, args):
    """The read-only checks. Returns what the write checks need."""
    reply = arc.call(0x1002)
    if not report(header_ok(reply) and u16(reply, 8) == SUCCESS, '0x1002 device name'):
        return None
    name = text(reply, 10, 10)
    report(len(reply) == 11 + len(name), '0x1002 name ends the packet', repr(name))

    reply = arc.call(0x1000)
    if not report(header_ok(reply) and u16(reply, 8) == SUCCESS and len(reply) >= 32,
                  '0x1000 channel counts'):
        return None
    tx, rx = u16(reply, 12), u16(reply, 14)
    info('counts', f'{tx} tx, {rx} rx, {u16(reply, 18)} slots per tx flow, '
         f'{u16(reply, 22)} tx flows, {u16(reply, 24)} rx flows')

    reply = arc.call(0x1003)
    try:
        ok = header_ok(reply) and u16(reply, 8) == SUCCESS
        strings = {k: text(reply, u16(reply, at)) for k, at in
                   (('model code', 16), ('port', 18), ('model', 22), ('display', 24))} if ok else {}
        report(ok and strings['model code'] is not None, '0x1003 device info',
               ', '.join(f'{k} {v!r}' for k, v in strings.items()))
    except (ValueError, struct.error) as e:
        report(False, '0x1003 device info', str(e))

    out = {'name': name, 'tx': tx, 'rx': rx}
    for opcode, label, parse, count, key in (
            (0x2000, 'tx channels', tx_records, tx, 'tx_pages'),
            (0x2010, 'tx names', tx_name_records, tx, 'tx_names'),
            (0x3000, 'rx channels', rx_records, rx, 'rx_pages')):
        try:
            records = pages(arc, opcode, count, parse)
            numbers = [r[0] for r in records]
            ok = numbers == list(range(1, count + 1))
            report(ok, f'{opcode:#06x} {label}', f'{len(records)} of {count}'
                   + ('' if ok else f', numbers {numbers[:8]}...'))
            out[key] = records
            if records:
                info(label, ', '.join(repr(r[1:]) for r in records[:4])
                     + (' ...' if len(records) > 4 else ''))
        except (ValueError, struct.error) as e:
            report(False, f'{opcode:#06x} {label}', str(e))
            out[key] = []

    values = properties(arc, [0x0210, 0x0213, 0x0214, 0x8205, 0x8301])
    if report(values is not None, '0x1100 properties'):
        info('properties', ', '.join(f'{pid:#06x} ' + ('-' if v is None else '?' if v is False
                                                       else f'{v} ns' if pid & 0x8000 else str(v))
                                     for pid, v in values.items()))
    return out


def properties(arc, ids):
    """Reads properties with 0x1100: {id: value}, None for an id not
    answered, False for a pointer outside the reply; None if refused."""
    reply = arc.call(0x1100, bytes([0, len(ids)]) + struct.pack(f'>{len(ids)}H', *ids))
    if not (header_ok(reply) and u16(reply, 8) == SUCCESS):
        return None
    rows = {u16(reply, 12 + 4 * i): u16(reply, 14 + 4 * i) for i in range(reply[11])}
    values = {}
    for pid in ids:
        if pid not in rows:
            values[pid] = None
        elif pid & 0x8000:
            at = rows[pid]
            values[pid] = u32(reply, at) if 12 + 4 * reply[11] <= at <= len(reply) - 4 else False
        else:
            values[pid] = rows[pid]
    return values


LATENCY_PREAMBLE = bytes.fromhex('05048205002002110004830100240310000483028306')


def set_latency(arc, us):
    """Sets the latency as Dante Controller does (0x1101: the preamble, then
    the latency in ns twice) and reads it back (0x8205 unicast, 0x8301
    receive)."""
    ns = us * 1000
    reply = arc.call(0x1101, LATENCY_PREAMBLE + struct.pack('>II', ns, ns))
    if not report(header_ok(reply) and u16(reply, 8) == SUCCESS, f'0x1101 set latency {us} us'):
        return
    values = properties(arc, [0x8205, 0x8301])
    report(values == {0x8205: ns, 0x8301: ns}, 'latency read back', repr(values))


def create_multicast(arc, flow, channels):
    """Makes multicast transmit flow `flow` of `channels` as Dante Controller
    does for a device without capability bit 0x1000 (0x2201, protocol
    0x2729; section 3, "0x2201, 0x2202 and 0x2200 with a multicast flow"),
    then reads its group and port from the flow list (0x2200)."""
    n = len(channels)
    body = struct.pack('>HHHHH', 0x0101, 0x0010, 0x0000, flow, 0x0002)
    body += bytes(8)                          # 20-27: the device's rate, encoding
    body += struct.pack('>HH', 0, n)          # 28: no addresses; 30: channels
    body += b''.join(struct.pack('>H', c) for c in channels)
    end = 32 + 2 * n + 2
    block = (end + 3) // 4 * 4
    body += struct.pack('>H', block) + bytes(block - end)
    # The block: the byte 0x0A, no frames per packet or label, media class 1
    # at +16.
    body += bytes([0x0A]) + bytes(15) + struct.pack('>H', 1) + bytes(2)
    reply = arc.call(0x2201, body, protocol=FLOW_PROTOCOL)
    if not report(header_ok(reply, protocol=FLOW_PROTOCOL) and u16(reply, 8) == SUCCESS and len(reply) == 16
                  and u16(reply, 14) == flow, f'0x2201 make multicast flow {flow} of {channels}',
                  '' if reply is None else reply.hex()):
        return None
    listed = multicast_flows(arc)
    found = [f for f in listed if f[0] == flow]
    if report(len(found) == 1 and found[0][4] == channels, '0x2200 lists it', repr(listed)):
        info('multicast flow', f'{flow}: {found[0][1]}:{found[0][2]}, {found[0][3]} frames per packet')
        return found[0]
    return None


def multicast_flows(arc):
    """(flow, group, port, frames per packet, channels) of each transmit flow
    in the 0x2200 list, all pages."""
    flows, first = [], 1
    for _ in range(100):
        reply = arc.call(0x2200, bytes([0, 1]) + struct.pack('>HH', first, 0xFFFF),
                         protocol=FLOW_PROTOCOL)
        if not header_ok(reply, protocol=FLOW_PROTOCOL) or u16(reply, 8) not in (SUCCESS, MORE):
            break
        count = reply[11]
        for i in range(count):
            at = u16(reply, 12 + 2 * i)
            flow, n, address = u16(reply, at), u16(reply, at + 14), u16(reply, at + 16)
            channels = [u16(reply, at + 18 + 2 * k) for k in range(n)]
            block = u16(reply, at + 18 + 2 * n)
            port = u16(reply, address + 2)
            group = socket.inet_ntoa(reply[address + 4:address + 8])
            flows.append((flow, group, port, u16(reply, block + 8), channels))
            first = flow + 1
        if u16(reply, 8) != MORE or count == 0:
            break
    return flows


def delete_multicast(arc, flow):
    """Deletes multicast transmit flow `flow` (0x2202)."""
    reply = arc.call(0x2202, struct.pack('>HHH', 0x0001, 0x0000, flow), protocol=FLOW_PROTOCOL)
    report(header_ok(reply, protocol=FLOW_PROTOCOL) and u16(reply, 8) == SUCCESS,
           f'0x2202 delete multicast flow {flow}',
           'no answer' if reply is None else reply.hex())
    report(all(f[0] != flow for f in multicast_flows(arc)), '0x2200 no longer lists it')


def write_all(arc, args, state, notices):
    """Subscribe, rename, clear; put everything back."""
    device = args.device

    def notice_kinds():
        return [n[34] for n in notices.collect(device, 0.6) if len(n) == 35 and u16(n, 0) == 0xFFFF]

    def rx_row(n):
        rows = pages(arc, 0x3000, state['rx'], rx_records)
        return next(r for r in rows if r[0] == n)

    channel, source_device = args.source.split('@', 1)
    names = channel.encode() + b'\0' + source_device.encode() + b'\0'
    # c = 2, n = 1: one record, names from offset 52 (section 3, 0x3010).
    body = bytes([2, 1]) + struct.pack('>HHH', 1, 52, 52 + len(channel) + 1)
    body += bytes(52 - 10 - len(body)) + names
    notices.collect(device, 0.1)
    reply = arc.call(0x3010, body)
    report(header_ok(reply) and u16(reply, 8) == SUCCESS and len(reply) == 10,
           '0x3010 subscribe rx 1', args.source)
    time.sleep(0.3)
    row = rx_row(1)
    report(row[2:4] == (channel, source_device), 'rx 1 shows the route',
           f'{row[2]}@{row[3]} status {row[4]:#06x}')
    info('notices after subscribe', notice_kinds())

    old_tx = state['tx_names'][0][1] if state['tx_names'] else None
    old_rx = state['rx_pages'][0][1] if state['rx_pages'] else None

    def rename(opcode, number, new):
        """0x2013 / 0x3001 (section 3): `new` None is the reset form."""
        if opcode == 0x2013:
            body = bytes([2, 1]) + struct.pack('>HHH', 0, number, 24) + bytes(6)
        else:
            body = bytes([2, 1]) + struct.pack('>HH', number, 20) + bytes(4)
        if new is not None:
            body += new.encode() + b'\0'
        return arc.call(opcode, body)

    reply = rename(0x2013, 1, 'arc-client-tx')
    report(header_ok(reply) and u16(reply, 8) == SUCCESS, '0x2013 rename tx 1',
           f'{len(reply) if reply else 0} bytes')
    names = pages(arc, 0x2010, state['tx'], tx_name_records)
    report(names and names[0][1] == 'arc-client-tx', '0x2010 shows the tx name')
    info('notices after tx rename', notice_kinds())

    reply = rename(0x3001, 1, 'arc-client-rx')
    report(header_ok(reply) and u16(reply, 8) == SUCCESS, '0x3001 rename rx 1',
           f'{len(reply) if reply else 0} bytes')
    report(rx_row(1)[1] == 'arc-client-rx', '0x3000 shows the rx name')
    info('notices after rx rename', notice_kinds())

    # Put the names back: the reset form, or the old names if it is refused.
    for opcode, old, label in ((0x2013, old_tx, 'tx'), (0x3001, old_rx, 'rx')):
        reply = rename(opcode, 1, None)
        result = u16(reply, 8) if header_ok(reply) else None
        info(f'{label} 1 reset form', f'result {result:#06x}' if result is not None else 'no reply')
        if result != SUCCESS:
            reply = rename(opcode, 1, old)
            report(header_ok(reply) and u16(reply, 8) == SUCCESS, f'{label} 1 renamed back', repr(old))
        info(f'notices after {label} reset', notice_kinds())
    names = pages(arc, 0x2010, state['tx'], tx_name_records)
    report(names and names[0][1] == old_tx and rx_row(1)[1] == old_rx, 'names back as before',
           f'{old_tx!r}, {old_rx!r}')

    reply = arc.call(0x3014, bytes([0, 1]) + struct.pack('>HH', 0, 1))
    report(header_ok(reply) and u16(reply, 8) == SUCCESS, '0x3014 clear rx 1')
    row = rx_row(1)
    report(row[2] is None and row[3] is None, 'rx 1 has no route', f'status {row[4]:#06x}')
    info('notices after clear', notice_kinds())


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument('local')
    p.add_argument('device')
    p.add_argument('--write', action='store_true')
    p.add_argument('--source', default=None)
    p.add_argument('--source-from', default=None)
    p.add_argument('--arc-port', type=int, default=ARC_PORT)
    p.add_argument('--cmc-port', type=int, default=CMC_PORT)
    p.add_argument('--latency', type=int, default=None, metavar='US')
    p.add_argument('--multicast', default=None, metavar='CH,CH')
    p.add_argument('--flow', type=int, default=64)
    p.add_argument('--delete-multicast', type=int, default=None, metavar='N')
    args = p.parse_args()

    heartbeats = Listener(args.local, HEARTBEAT)
    notices = Listener(args.local, NOTICES)
    arc = Arc(args.local, args.device, args.arc_port)
    print(f'== {args.device}')
    state = read_all(arc, args)

    reply, fixed = control_address(args.local, args.device, args.cmc_port)
    device_id = None
    if report(reply is not None and len(reply) == 32 and u16(reply, 0) == 0x1200
              and u16(reply, 8) == SUCCESS, 'cmc 0x1001 control address'):
        device_id = reply[12:20].hex()
        address = socket.inet_ntoa(reply[24:28])
        info('control address', f'{address}:{u16(reply, 28)}, id {device_id}, process {u16(reply, 10)}, '
             + ('answered only a request from port 8800' if fixed else 'answered the sender\'s port'))

    beats = [b for b in heartbeats.collect(args.device, 2.5)
             if len(b) >= 32 and u16(b, 0) == 0xFFFE and u16(b, 2) == len(b) and b[16:24] == b'Audinate']
    if report(len(beats) >= 1, 'heartbeat', f'{len(beats)} in 2.5 s'
              + (f', {len(beats[-1])} bytes' if beats else '')):
        report(device_id is None or beats[-1][8:16].hex() == device_id, 'heartbeat id matches cmc',
               beats[-1][8:16].hex())
        if len(beats) >= 2:
            # Notices share the counter, so it may step by more than 1.
            info('heartbeat sequence', f'{u16(beats[-2], 4)} -> {u16(beats[-1], 4)}')

    if args.write and state:
        if args.source_from:
            other = Arc(args.local, args.source_from, args.arc_port)
            reply = other.call(0x1002)
            tx = pages(other, 0x2000, 1, tx_records)
            args.source = f'{tx[0][2]}@{text(reply, 10, 10)}'
        elif not args.source:
            args.source = '01@nobody'
        try:
            write_all(arc, args, state, notices)
        except (ValueError, struct.error, StopIteration, TypeError) as e:
            report(False, 'write checks', f'{type(e).__name__}: {e}')

    if args.latency is not None and state:
        set_latency(arc, args.latency)

    if args.delete_multicast is not None:
        delete_multicast(arc, args.delete_multicast)
    if args.multicast:
        create_multicast(arc, args.flow, [int(c) for c in args.multicast.split(',')])

    print(f'== {failures} failed')
    sys.exit(1 if failures else 0)


if __name__ == '__main__':
    main()
