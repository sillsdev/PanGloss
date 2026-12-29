"""What instruction-count-windows.ps1 cannot do in PowerShell (x86_64 Windows).

`loop N` runs N iterations of `dec rcx; jnz`, so 2N instructions, to prove the counter.
`read <trace.etl> <pid>...` totals retired instructions per process id (its last process in the trace) from a
PMC-on-context-switch ETL and prints one JSON object; it never names a thread or a word.
"""
import ctypes as C
import json
import struct
import sys

PROCESS_PROVIDER_A = 0x3D6FA8D0
THREAD_PROVIDER_A = 0x3D6FA8D1
CSWITCH_OPCODE = 36
PMC_EXT_TYPE = 8


class GUID(C.Structure):
    _fields_ = [("a", C.c_uint32), ("b", C.c_uint16), ("c", C.c_uint16), ("d", C.c_ubyte * 8)]


class TZ(C.Structure):
    _fields_ = [("raw", C.c_ubyte * 172)]


class TraceLogfileHeader(C.Structure):
    _fields_ = [("BufferSize", C.c_uint32), ("Version", C.c_uint32), ("ProviderVersion", C.c_uint32), ("NumberOfProcessors", C.c_uint32),
                ("EndTime", C.c_int64), ("TimerResolution", C.c_uint32), ("MaximumFileSize", C.c_uint32), ("LogFileMode", C.c_uint32),
                ("BuffersWritten", C.c_uint32), ("StartBuffers", C.c_uint32), ("PointerSize", C.c_uint32), ("EventsLost", C.c_uint32),
                ("CpuSpeedInMHz", C.c_uint32), ("LoggerName", C.c_void_p), ("LogFileName", C.c_void_p), ("TimeZone", TZ),
                ("BootTime", C.c_int64), ("PerfFreq", C.c_int64), ("StartTime", C.c_int64), ("ReservedFlags", C.c_uint32), ("BuffersLost", C.c_uint32)]


class EventHeader(C.Structure):
    _fields_ = [("Size", C.c_uint16), ("HeaderType", C.c_uint16), ("Flags", C.c_uint16), ("EventProperty", C.c_uint16),
                ("ThreadId", C.c_uint32), ("ProcessId", C.c_uint32), ("TimeStamp", C.c_int64), ("ProviderId", GUID),
                ("Id", C.c_uint16), ("Version", C.c_ubyte), ("Channel", C.c_ubyte), ("Level", C.c_ubyte), ("Opcode", C.c_ubyte),
                ("Task", C.c_uint16), ("Keyword", C.c_uint64), ("ProcessorTime", C.c_uint64), ("ActivityId", GUID)]


class ExtItem(C.Structure):
    _fields_ = [("Reserved1", C.c_uint16), ("ExtType", C.c_uint16), ("Linkage", C.c_uint16), ("DataSize", C.c_uint16), ("DataPtr", C.c_uint64)]


class EventRecord(C.Structure):
    _fields_ = [("EventHeader", EventHeader), ("ProcessorNumber", C.c_ubyte), ("Alignment", C.c_ubyte), ("LoggerId", C.c_uint16),
                ("ExtendedDataCount", C.c_uint16), ("UserDataLength", C.c_uint16), ("ExtendedData", C.POINTER(ExtItem)),
                ("UserData", C.c_void_p), ("UserContext", C.c_void_p)]


# WINFUNCTYPE exists only on Windows; Tally is plain Python, so tests can import this module elsewhere.
CALLBACK = C.WINFUNCTYPE(None, C.POINTER(EventRecord)) if hasattr(C, "WINFUNCTYPE") else C.c_void_p


class LogFile(C.Structure):
    _fields_ = [("LogFileName", C.c_wchar_p), ("LoggerName", C.c_wchar_p), ("CurrentTime", C.c_int64), ("BuffersRead", C.c_uint32),
                ("ProcessTraceMode", C.c_uint32), ("CurrentEvent", C.c_ubyte * 88), ("LogfileHeader", TraceLogfileHeader),
                ("BufferCallback", C.c_void_p), ("BufferSize", C.c_uint32), ("Filled", C.c_uint32), ("EventsLost", C.c_uint32),
                ("EventRecordCallback", CALLBACK), ("IsKernelTrace", C.c_uint32), ("Context", C.c_void_p)]


class Tally:
    """Instruction totals from the counter snapshot on each context switch, kept for the last process that held each wanted pid.

    Windows reuses a pid once no handle to its process is open, so an earlier process in the trace can share a measured pid;
    the caller holds each run's handle until the trace stops, so a run is its pid's last process.
    """

    def __init__(self, pids):
        self.pids = list(pids)
        self.generation = {p: 0 for p in pids}  # process starts seen for each wanted pid
        self.owner = {}  # tid -> (pid, generation) of the thread that last started with that tid
        self.totals = {}  # (pid, generation) -> instructions
        self.last = {}  # cpu -> (counter, thread switched in)
        self.gaps = []  # owners of the threads each gap touched
        self.state = {"switches": 0, "counters": 0, "callback_errors": 0}

    def process_start(self, pid):
        if pid in self.generation:
            self.generation[pid] += 1

    def thread_start(self, pid, tid):
        self.owner[tid] = (pid, self.generation[pid]) if pid in self.generation else None

    def cswitch(self, cpu, new, old, counters):
        self.state["switches"] += 1
        self.state["counters"] = len(counters)
        prev = self.last.get(cpu)
        self.last[cpu] = (counters[0], new)
        if prev is None:
            return
        owner = self.owner.get(old)
        if prev[1] == old:
            if owner is not None:
                self.totals[owner] = self.totals.get(owner, 0) + counters[0] - prev[0]
        else:
            touched = {o for o in (owner, self.owner.get(prev[1])) if o is not None}
            if touched:
                self.gaps.append(touched)

    def report(self):
        final = {p: (p, self.generation[p]) for p in self.pids}
        on_target = sum(1 for owners in self.gaps if any(o == final[o[0]] for o in owners))
        return dict(self.state, gaps_on_target=on_target,
                    instructions={str(p): self.totals.get(final[p], 0) for p in self.pids})


def totals(path, pids):
    tally = Tally(pids)

    def handle(record):
        r = record.contents
        h = r.EventHeader
        if h.ProviderId.a == PROCESS_PROVIDER_A:
            # Process start and rundown: UniqueProcessKey (8 bytes on x64), then ProcessId.
            if h.Opcode in (1, 3) and r.UserDataLength >= 12:
                tally.process_start(struct.unpack("<I", C.string_at(r.UserData + 8, 4))[0])
            return
        if h.ProviderId.a != THREAD_PROVIDER_A:
            return
        if h.Opcode in (1, 3) and r.UserDataLength >= 8:
            tally.thread_start(*struct.unpack("<II", C.string_at(r.UserData, 8)))
            return
        if h.Opcode != CSWITCH_OPCODE:
            return
        new, old = struct.unpack("<II", C.string_at(r.UserData, 8))
        for i in range(r.ExtendedDataCount):
            e = r.ExtendedData[i]
            if e.ExtType == PMC_EXT_TYPE:
                tally.cswitch(r.ProcessorNumber, new, old, struct.unpack(f"<{e.DataSize // 8}Q", C.string_at(e.DataPtr, e.DataSize)))
                return

    def on_event(record):
        try:
            handle(record)
        except Exception:
            tally.state["callback_errors"] += 1

    adv = C.windll.advapi32
    adv.OpenTraceW.restype = C.c_uint64
    adv.OpenTraceW.argtypes = [C.POINTER(LogFile)]
    adv.ProcessTrace.argtypes = [C.POINTER(C.c_uint64), C.c_uint32, C.c_void_p, C.c_void_p]
    adv.CloseTrace.argtypes = [C.c_uint64]
    log = LogFile()
    log.LogFileName = path
    log.ProcessTraceMode = 0x10000000 | 0x00001000
    keep = CALLBACK(on_event)
    log.EventRecordCallback = keep
    handle_id = adv.OpenTraceW(C.byref(log))
    if handle_id == 0xFFFFFFFFFFFFFFFF:
        raise SystemExit(f"OpenTrace failed {C.GetLastError()}")
    rc = adv.ProcessTrace(C.byref(C.c_uint64(handle_id)), 1, None, None)
    adv.CloseTrace(handle_id)
    return dict(tally.report(), rc=rc, events_lost=log.LogfileHeader.EventsLost, buffers_lost=log.LogfileHeader.BuffersLost)


def known_loop(n):
    k = C.windll.kernel32
    k.VirtualAlloc.restype = C.c_void_p
    k.VirtualAlloc.argtypes = [C.c_void_p, C.c_size_t, C.c_uint32, C.c_uint32]
    code = bytes.fromhex("48ffc975fbc3")  # dec rcx; jnz -5; ret
    mem = k.VirtualAlloc(None, 4096, 0x3000, 0x40)
    C.memmove(mem, code, len(code))
    C.CFUNCTYPE(None, C.c_uint64)(mem)(n)


if __name__ == "__main__":
    if sys.argv[1] == "loop":
        known_loop(int(sys.argv[2]))
    elif sys.argv[1] == "read":
        print(json.dumps(totals(sys.argv[2], [int(p) for p in sys.argv[3:]])))
    else:
        raise SystemExit("usage: loop N | read <trace.etl> <pid>...")
