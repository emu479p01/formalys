# Formalys for Docker Compose: synthetic instance, Linux amd64.
# The build context is the packaged kit folder. It holds no keys, certificates
# or databases; all private state is created at run time in the /data volume.
FROM debian:trixie-slim@sha256:353279db7fe205451ab3aaf24621c31ce51c344b72fc8a1e9e8003dc03833747

RUN apt-get update \
    && apt-get install -y --no-install-recommends curl openssl python3 util-linux \
    && rm -rf /var/lib/apt/lists/*

# A new named volume copies this directory's owner and mode on first mount, so
# the non-root user can write to it.
RUN install -d -o 10001 -g 10001 -m 0700 /data

# Program files stay root-owned, so the runtime user cannot change them.
WORKDIR /opt/formalys
COPY --chmod=0755 entrypoint.sh formalys-home formalys-web ./
COPY --chmod=0644 formalys-runner.py LICENSE ./
COPY --chmod=0755 release-keys ./release-keys
# Packager always writes build-info.json. Production builds set test-build false.
COPY --chmod=0644 build-info.json ./

ENV FORMALYS_HOME=/data/home
ENV FORMALYS_INSTANCE=home
ENV FORMALYS_ENV=DEV
ENV FORMALYS_ORIGIN=https://formalys.test:18443
ENV FORMALYS_MODE=tls
ENV FORMALYS_LISTEN=127.0.0.1:18443

USER 10001:10001
ENTRYPOINT ["/opt/formalys/entrypoint.sh"]
CMD ["serve"]
