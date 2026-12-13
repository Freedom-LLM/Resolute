#!/usr/bin/env python3

import ctypes
import os
import sys
import time

CAVEAT = (
    "This probe answers for the machine it runs on. Run it unprivileged, and in\n"
    "the container the daemon will run in - a bare run on a host that refuses\n"
    "unprivileged namespaces reports a refusal, which is a fact about the host\n"
    "and not an answer about the design."
)


libc = ctypes.CDLL(None, use_errno=True)

CLONE_NEWUSER = 0x10000000
CLONE_NEWNET = 0x40000000
NOBODY_UID = 65534


def err():
    return os.strerror(ctypes.get_errno())


def unshare(flags):
    ctypes.set_errno(0)
    return libc.unshare(flags)


def setns(fd, nstype):
    ctypes.set_errno(0)
    return libc.setns(fd, nstype)


def start_holder():
    outer_uid, outer_gid = os.getuid(), os.getgid()
    ready_r, ready_w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(ready_r)
        rc = unshare(CLONE_NEWUSER | CLONE_NEWNET)
        if rc != 0:
            os.write(ready_w, b"F")
            os._exit(1)
        def write_raw(path, text):
            try:
                fd = os.open(path, os.O_WRONLY)
            except OSError:
                return False
            try:
                os.write(fd, text.encode())
                return True
            except OSError:
                return False
            finally:
                os.close(fd)

        write_raw("/proc/self/setgroups", "deny\n")
        uid, gid = outer_uid, outer_gid
        if not write_raw("/proc/self/uid_map", f"0 {uid} 1\n"):
            os.write(ready_w, b"U")
            os._exit(1)
        if not write_raw("/proc/self/gid_map", f"0 {gid} 1\n"):
            os.write(ready_w, b"G")
            os._exit(1)
        os.write(ready_w, b"K")
        os.close(ready_w)
        time.sleep(60)
        os._exit(0)
    os.close(ready_w)
    ok = os.read(ready_r, 1)
    os.close(ready_r)
    if ok != b"K":
        os.waitpid(pid, 0)
        where = {b"F": "unshare", b"U": "uid_map", b"G": "gid_map"}.get(ok, repr(ok))
        print(f"  holder failed at: {where}")
        return None
    return pid


def try_join(holder_pid, drop_privileges):
    read_fd, write_fd = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(read_fd)

        def say(msg):
            os.write(write_fd, (msg + "\n").encode())

        if drop_privileges:
            try:
                os.setgid(NOBODY_UID)
                os.setuid(NOBODY_UID)
            except OSError as exc:
                say(f"  could not drop privileges: {exc}")
                os._exit(2)
            say(f"  running as uid={os.getuid()}")
        else:
            say(f"  running as uid={os.getuid()}")

        try:
            user_fd = os.open(f"/proc/{holder_pid}/ns/user", os.O_RDONLY)
            net_fd = os.open(f"/proc/{holder_pid}/ns/net", os.O_RDONLY)
        except OSError as exc:
            say(f"  FAIL could not even open the holder's ns files: {exc}")
            os._exit(1)

        if setns(user_fd, CLONE_NEWUSER) != 0:
            say(f"  FAIL setns(user) -> {err()}")
            os._exit(1)
        say("  ok   setns(user)")

        if setns(net_fd, CLONE_NEWNET) != 0:
            say(f"  FAIL setns(net) -> {err()}")
            os._exit(1)
        say("  ok   setns(net)")

        mine = os.stat("/proc/self/ns/net").st_ino
        theirs = os.stat(f"/proc/{holder_pid}/ns/net").st_ino
        if mine != theirs:
            say(f"  FAIL joined a DIFFERENT netns: {mine} != {theirs}")
            os._exit(1)
        say(f"  ok   same netns inode as the holder ({mine})")
        os._exit(0)

    os.close(write_fd)
    out = b""
    while True:
        chunk = os.read(read_fd, 4096)
        if not chunk:
            break
        out += chunk
    os.close(read_fd)
    _, status = os.waitpid(pid, 0)
    sys.stdout.write(out.decode())
    return os.WIFEXITED(status) and os.WEXITSTATUS(status) == 0


def main():
    print(CAVEAT)
    print(f"probe running as uid={os.getuid()}")

    before = os.stat("/proc/self/ns/net").st_ino
    print(f"probe's own netns inode: {before}")

    holder = start_holder()
    if holder is None:
        print("SKIPPED: the holder could not be created - see the step named above")
        return 3
    held = os.stat(f"/proc/{holder}/ns/net").st_ino
    print(f"holder pid={holder} netns inode: {held}")
    if held == before:
        print("SKIPPED: the holder did not actually get a new netns")
        return 3

    print("\nSAME UID AS THE HOLDER (the product's situation):")
    same_uid = try_join(holder, drop_privileges=False)

    print("\nA DIFFERENT, LESSER UID (not the product's situation - see below):")
    other_uid = try_join(holder, drop_privileges=True)

    print("\n" + "=" * 62)
    if same_uid:
        print("JOINABLE. A tool child can setns into a holder's namespaces even")
        print("unprivileged, because joining the USER namespace first grants the")
        print("full capability set inside it. The assumption is WRONG: the holder")
        print("does NOT need to fork the tools. It needs to exist and stay alive.")
    else:
        print("NOT JOINABLE. The assumption holds and the holder must FORK the tools.")
    if not other_uid:
        print("")
        print("(A different, lesser uid could not join. That is expected and is")
        print(" not the product's case - it cannot read another user's /proc.)")
    print("=" * 62)

    os.kill(holder, 9)
    os.waitpid(holder, 0)
    return 0 if same_uid else 1


if __name__ == "__main__":
    sys.exit(main())
