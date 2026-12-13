FROM docker.io/library/fedora@sha256:43b29f65a41eb9c35e1cd5323e3bdf3b655c2357a9f4f1ff2f9c2798e5045d80
RUN dnf install -y openssh-clients openssh-server git rsync iproute python3 util-linux shadow-utils procps-ng && dnf clean all && mkdir -p /run/sshd /usr/lib/openssh && ln -s /usr/libexec/openssh/sftp-server /usr/lib/openssh/sftp-server
