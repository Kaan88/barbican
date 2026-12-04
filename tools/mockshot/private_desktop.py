"""Start a probe process on its own Windows desktop without switching to it."""
import _winapi
import ctypes as c
from ctypes import wintypes as w
import msvcrt
import os
import subprocess
import uuid


class StartupInfo(c.Structure):
    _fields_ = [
        ("cb", w.DWORD), ("reserved", w.LPWSTR), ("desktop", w.LPWSTR), ("title", w.LPWSTR),
        ("x", w.DWORD), ("y", w.DWORD), ("width", w.DWORD), ("height", w.DWORD),
        ("columns", w.DWORD), ("rows", w.DWORD), ("fill", w.DWORD), ("flags", w.DWORD),
        ("show", w.WORD), ("reserved2", w.WORD), ("data", c.c_void_p),
        ("stdin", w.HANDLE), ("stdout", w.HANDLE), ("stderr", w.HANDLE),
    ]


class ProcessInfo(c.Structure):
    _fields_ = [("process", w.HANDLE), ("thread", w.HANDLE), ("pid", w.DWORD), ("tid", w.DWORD)]


class PrivateProcess:
    def __init__(self, exe, env, log, args=()):
        self.user = c.WinDLL("user32", use_last_error=True)
        kernel = c.WinDLL("kernel32", use_last_error=True)
        self.user.CreateDesktopW.argtypes = [w.LPCWSTR, w.LPCWSTR, c.c_void_p, w.DWORD, w.DWORD, c.c_void_p]
        self.user.CreateDesktopW.restype = w.HANDLE
        self.user.CloseDesktop.argtypes = [w.HANDLE]
        self.user.GetThreadDesktop.argtypes = [w.DWORD]
        self.user.GetThreadDesktop.restype = w.HANDLE
        self.user.GetUserObjectInformationW.argtypes = [w.HANDLE, c.c_int, c.c_void_p, w.DWORD, c.POINTER(w.DWORD)]
        kernel.CreateProcessW.argtypes = [
            w.LPCWSTR, w.LPWSTR, c.c_void_p, c.c_void_p, w.BOOL, w.DWORD, c.c_void_p, w.LPCWSTR,
            c.POINTER(StartupInfo), c.POINTER(ProcessInfo),
        ]
        self.name = "mdmail-probe-" + uuid.uuid4().hex
        self.desktop = self.user.CreateDesktopW(self.name, None, None, 0, 0x10000000, None)
        if not self.desktop:
            raise c.WinError(c.get_last_error())
        self.info = ProcessInfo()
        try:
            with open(os.devnull, "rb") as stdin:
                source, sink = (msvcrt.get_osfhandle(file.fileno()) for file in [stdin, log])
                handles = [source, sink]
                for handle in handles:
                    os.set_handle_inheritable(handle, True)
                try:
                    startup = StartupInfo(cb=c.sizeof(StartupInfo), desktop="WinSta0\\" + self.name,
                                          flags=0x101, show=4, stdin=source, stdout=sink, stderr=sink)
                    command = c.create_unicode_buffer(subprocess.list2cmdline([str(exe), *args]))
                    block = c.create_unicode_buffer("".join(f"{k}={v}\0" for k, v in sorted(env.items(), key=lambda kv: kv[0].upper())) + "\0")
                    if not kernel.CreateProcessW(str(exe), command, None, None, True, 0x400, block, None,
                                                 c.byref(startup), c.byref(self.info)):
                        raise c.WinError(c.get_last_error())
                finally:
                    for handle in handles:
                        os.set_handle_inheritable(handle, False)
        except BaseException:
            self.user.CloseDesktop(self.desktop)
            raise
        self.pid = self.info.pid
        _winapi.CloseHandle(self.info.thread)

    def desktop_verified(self):
        handle = self.user.GetThreadDesktop(self.info.tid)
        name = c.create_unicode_buffer(256)
        needed = w.DWORD()
        return bool(handle and self.user.GetUserObjectInformationW(handle, 2, name, c.sizeof(name), c.byref(needed))
                    and name.value == self.name)

    def poll(self):
        return self.wait(0) if _winapi.WaitForSingleObject(self.info.process, 0) == _winapi.WAIT_OBJECT_0 else None

    def wait(self, timeout):
        if _winapi.WaitForSingleObject(self.info.process, int(timeout * 1000)) != _winapi.WAIT_OBJECT_0:
            raise subprocess.TimeoutExpired("mdmail", timeout)
        return _winapi.GetExitCodeProcess(self.info.process)

    def kill(self):
        if self.poll() is None:
            _winapi.TerminateProcess(self.info.process, 1)
            self.wait(8)

    def close(self):
        _winapi.CloseHandle(self.info.process)
        self.user.CloseDesktop(self.desktop)
