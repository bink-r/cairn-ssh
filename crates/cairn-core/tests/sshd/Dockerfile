# OpenSSH server for integration tests and scripts/dev-sshd.ps1.
# The image holds no secrets: host keys, the password, and authorized keys are
# set up by the entrypoint when a container starts.
FROM debian:trixie-20261218-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979

# Installing openssh-server generates host keys, so they are removed in the same
# layer. A password of '*' disables password login without locking the account,
# which would also block key login. fish is put aside, because Cairn starts it
# wherever it finds it. The entrypoint puts it back if a test wants it.
RUN apt-get update \
    && apt-get install -y --no-install-recommends openssh-server procps vim \
        fish sudo zsh \
    && rm -rf /var/lib/apt/lists/* \
    && rm -f /etc/ssh/ssh_host_* \
    && useradd --create-home --shell /bin/bash cairn \
    && usermod --password '*' cairn \
    && usermod --append --groups sudo cairn \
    && touch /home/cairn/.zshrc \
    && mv /usr/bin/fish /usr/libexec/fish

COPY --chmod=0755 entrypoint.sh /usr/local/bin/cairn-sshd

EXPOSE 22
ENTRYPOINT ["/usr/local/bin/cairn-sshd"]
