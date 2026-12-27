#!/bin/sh
# Configures and starts sshd from CAIRN_TEST_* variables. Everything is logged to
# stderr, so the order of the lines in the container log is reliable.
#
#   CAIRN_TEST_PASSWORD             password of user cairn; empty: no password login
#   CAIRN_TEST_AUTHORIZED_KEYS      authorized_keys content; empty: no key is accepted
#   CAIRN_TEST_AUTH                 password (default) or keyboard-interactive
#   CAIRN_TEST_HOST_KEY             ed25519 (default), rsa, ecdsa, or all three
#   CAIRN_TEST_HOST_KEY_ALGORITHMS  if set, passed to sshd as HostKeyAlgorithms
#   CAIRN_TEST_SHELL                login shell of user cairn; default /bin/bash
#   CAIRN_TEST_FISH                 if set, the shell fish is there
#   CAIRN_TEST_ROOT                 if set, root can log in too, with the same keys
#   CAIRN_TEST_MAX_SESSIONS         if set, passed to sshd as MaxSessions
set -eu

if [ -n "${CAIRN_TEST_FISH:-}" ]; then
    ln -sf /usr/libexec/fish /usr/bin/fish
fi
usermod --shell "${CAIRN_TEST_SHELL:-/bin/bash}" cairn
unset CAIRN_TEST_SHELL CAIRN_TEST_FISH

password=${CAIRN_TEST_PASSWORD:-}
authorized_keys=${CAIRN_TEST_AUTHORIZED_KEYS:-}
auth=${CAIRN_TEST_AUTH:-password}
host_key=${CAIRN_TEST_HOST_KEY:-ed25519}
host_key_algorithms=${CAIRN_TEST_HOST_KEY_ALGORITHMS:-}
unset CAIRN_TEST_PASSWORD CAIRN_TEST_AUTHORIZED_KEYS

die() {
    echo "cairn-sshd: $*" >&2
    exit 1
}

password_auth=no
kbd_interactive_auth=no
if [ -n "$password" ]; then
    printf 'cairn:%s\n' "$password" | chpasswd
    case $auth in
        password) password_auth=yes ;;
        keyboard-interactive) kbd_interactive_auth=yes ;;
        *) die "unknown CAIRN_TEST_AUTH: $auth" ;;
    esac
fi

install -d -m 700 -o cairn -g cairn /home/cairn/.ssh
printf '%s\n' "$authorized_keys" > /home/cairn/.ssh/authorized_keys
chown cairn:cairn /home/cairn/.ssh/authorized_keys
chmod 600 /home/cairn/.ssh/authorized_keys

users=cairn
root_login=no
if [ -n "${CAIRN_TEST_ROOT:-}" ]; then
    users="cairn root"
    root_login=prohibit-password
    install -d -m 700 /root/.ssh
    install -m 600 /home/cairn/.ssh/authorized_keys /root/.ssh/authorized_keys
fi
max_sessions=${CAIRN_TEST_MAX_SESSIONS:-10}
unset CAIRN_TEST_ROOT CAIRN_TEST_MAX_SESSIONS

case $host_key in
    ed25519 | rsa | ecdsa) types=$host_key ;;
    all) types="ed25519 rsa ecdsa" ;;
    *) die "unknown CAIRN_TEST_HOST_KEY: $host_key" ;;
esac
key_files=
for type in $types; do
    case $type in
        ed25519) bits= ;;
        rsa) bits=3072 ;;
        ecdsa) bits=256 ;;
    esac
    key_file=/etc/ssh/ssh_host_${type}_key
    # A restarted container keeps its key.
    if [ ! -f "$key_file" ]; then
        ssh-keygen -q -t "$type" ${bits:+-b "$bits"} -N '' -f "$key_file"
    fi
    key_files="$key_files $key_file"
done

config=/etc/ssh/cairn_sshd_config
# PerSourcePenalties would make sshd refuse connections after the failed logins
# that the tests make on purpose.
# Without a UTF-8 locale, bash shows typed letters such as "é" as octal codes.
cat > "$config" <<CONFIG
Port 22
PermitRootLogin $root_login
AllowUsers $users
MaxSessions $max_sessions
PubkeyAuthentication yes
PasswordAuthentication $password_auth
KbdInteractiveAuthentication $kbd_interactive_auth
UsePAM yes
PerSourcePenalties no
LogLevel VERBOSE
PrintMotd no
SetEnv LANG=C.UTF-8
Subsystem sftp internal-sftp
CONFIG
for key_file in $key_files; do
    echo "HostKey $key_file" >> "$config"
done
if [ -n "$host_key_algorithms" ]; then
    echo "HostKeyAlgorithms $host_key_algorithms" >> "$config"
fi

# "host-key <type> <SHA256 fingerprint>" and "host-public-key <type> <base64>"
# for every key, in the same order.
for key_file in $key_files; do
    type=$(cut -d ' ' -f 1 "$key_file.pub")
    fingerprint=$(ssh-keygen -l -E sha256 -f "$key_file.pub" | cut -d ' ' -f 2)
    echo "host-key $type $fingerprint" >&2
    echo "host-public-key $(cut -d ' ' -f 1,2 "$key_file.pub")" >&2
done

mkdir -p /run/sshd
exec /usr/sbin/sshd -D -e -f "$config"
