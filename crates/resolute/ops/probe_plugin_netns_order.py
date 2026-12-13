#!/usr/bin/env python3

import ctypes, os, sys

CAVEAT = (
    "This probe answers for the machine it runs on. Run it unprivileged, and in\n"
    "the container the daemon will run in - a bare run on a host that refuses\n"
    "unprivileged namespaces reports a refusal, which is a fact about the host\n"
    "and not an answer about the design."
)


libc = ctypes.CDLL("libc.so.6", use_errno=True)
CLONE_NEWNS = 0x00020000
CLONE_NEWUSER = 0x10000000
CLONE_NEWNET = 0x40000000


def fail(what):
    return "%s: %s" % (what, os.strerror(ctypes.get_errno()))


def unshare(flags, what):
    if libc.unshare(flags) != 0:
        raise RuntimeError(fail(what))


def map_self(uid, gid):
    try:
        with open("/proc/self/setgroups", "w") as f:
            f.write("deny\n")
    except OSError:
        pass
    with open("/proc/self/uid_map", "w") as f:
        f.write("%d %d 1\n" % (uid, uid))
    with open("/proc/self/gid_map", "w") as f:
        f.write("%d %d 1\n" % (gid, gid))


def netns_inode():
    return os.stat("/proc/self/ns/net").st_ino


def userns_inode():
    return os.stat("/proc/self/ns/user").st_ino


def question_a(uid, gid):
    r, w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(r)
        out = []
        try:
            unshare(CLONE_NEWUSER | CLONE_NEWNS, "unshare #1 (sandbox)")
            map_self(uid, gid)
            out.append("sandbox userns=%d netns=%d" % (userns_inode(), netns_inode()))
            unshare(CLONE_NEWUSER | CLONE_NEWNET, "unshare #2 (egress)")
            map_self(uid, gid)
            out.append("egress   userns=%d netns=%d" % (userns_inode(), netns_inode()))
            out.append("A: NESTED UNSHARE WORKS")
        except Exception as problem:
            out.append("A: NESTED UNSHARE FAILED - %s" % problem)
        os.write(w, ("\n".join(out)).encode())
        os._exit(0)
    os.close(w)
    text = b""
    while True:
        chunk = os.read(r, 4096)
        if not chunk:
            break
        text += chunk
    os.close(r)
    os.waitpid(pid, 0)
    return text.decode()


def question_b(uid, gid):
    hr, hw = os.pipe()
    holder = os.fork()
    if holder == 0:
        os.close(hr)
        try:
            unshare(CLONE_NEWUSER | CLONE_NEWNET, "holder unshare")
            map_self(uid, gid)
            os.write(hw, b"ready")
        except Exception:
            os.write(hw, b"failed")
        try:
            os.read(hr if False else 0, 0)
        except Exception:
            pass
        import time

        time.sleep(5)
        os._exit(0)
    os.close(hw)
    if os.read(hr, 5) != b"ready":
        os.close(hr)
        os.waitpid(holder, 0)
        return "B: the holder itself could not build its namespaces"
    os.close(hr)

    r, w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(r)
        out = []
        try:
            fd = os.open("/proc/%d/ns/user" % holder, os.O_RDONLY)
            fd2 = os.open("/proc/%d/ns/net" % holder, os.O_RDONLY)
            unshare(CLONE_NEWUSER | CLONE_NEWNS, "unshare (sandbox)")
            map_self(uid, gid)
            out.append("sandbox userns=%d" % userns_inode())
            if libc.setns(fd, CLONE_NEWUSER) != 0:
                raise RuntimeError(fail("setns(user) into the sibling holder"))
            if libc.setns(fd2, CLONE_NEWNET) != 0:
                raise RuntimeError(fail("setns(net) into the sibling holder"))
            out.append("joined   userns=%d netns=%d" % (userns_inode(), netns_inode()))
            out.append("B: JOINING A SIBLING HOLDER FROM INSIDE A USERNS WORKS")
        except Exception as problem:
            out.append("B: JOINING A SIBLING HOLDER FAILED - %s" % problem)
        os.write(w, ("\n".join(out)).encode())
        os._exit(0)
    os.close(w)
    text = b""
    while True:
        chunk = os.read(r, 4096)
        if not chunk:
            break
        text += chunk
    os.close(r)
    os.waitpid(pid, 0)
    os.kill(holder, 9)
    os.waitpid(holder, 0)
    return text.decode()


def main():
    print(CAVEAT)
    uid, gid = os.getuid(), os.getgid()
    print("running as uid=%d gid=%d" % (uid, gid))
    print("--- A: can the egress step unshare a SECOND user namespace?")
    print(question_a(uid, gid))
    print()
    print("--- B: can it setns into a SIBLING holder instead?")
    print(question_b(uid, gid))


if __name__ == "__main__":
    main()
