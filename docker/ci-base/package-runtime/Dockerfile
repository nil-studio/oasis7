FROM ghcr.io/nil-studio/oasis7/ci-rust-full-regression@sha256:d673f5ff6fe58b0b5a6c838ba2d08925167457585bfe9299bf55228e6be738df AS runtime-base
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y --no-install-recommends \
    && rm -rf /var/lib/apt/lists/*

FROM runtime-base AS distributions
COPY artifacts.json prepare.py /opt/package-runtime-build/
RUN python3 /opt/package-runtime-build/prepare.py fetch /tmp/package-distributions

FROM runtime-base AS python-tools
COPY --from=distributions /tmp/package-distributions /tmp/package-distributions
COPY artifacts.json prepare.py /opt/package-runtime-build/
RUN --network=none python3 /opt/package-runtime-build/prepare.py install-python /tmp/package-distributions /opt/oasis7-package-python

FROM runtime-base AS worker-tools
ENV CARGO_HOME=/tmp/package-worker-cargo
ENV RUSTUP_AUTO_INSTALL=0
COPY --from=distributions /tmp/package-distributions /tmp/package-distributions
COPY artifacts.json prepare.py /opt/package-runtime-build/
RUN --network=none python3 /opt/package-runtime-build/prepare.py extract-worker /tmp/package-distributions /tmp/package-worker-source
RUN cargo fetch --locked --manifest-path /tmp/package-worker-source/Cargo.toml
RUN --network=none cargo install --locked --offline --path /tmp/package-worker-source --root /opt/oasis7-worker

FROM runtime-base AS rust-package-runtime
RUN apt-get update \
    && apt-get install -y --no-install-recommends netcat-openbsd \
        -o 'Dpkg::Options::=--path-include=/usr/share/doc/netcat-openbsd/*' \
        -o 'Dpkg::Options::=--path-include=/usr/share/man/man1/nc_openbsd.1.gz' \
        -o 'Dpkg::Options::=--path-include=/usr/share/man/man1/nc.openbsd.1.gz' \
    && rm -rf /var/lib/apt/lists/*
COPY --from=python-tools /opt/oasis7-package-python /opt/oasis7-package-python
COPY --from=worker-tools /opt/oasis7-worker/bin/worker-build /opt/oasis7-worker/bin/worker-build
COPY --from=worker-tools /tmp/package-worker-source/Cargo.lock /opt/oasis7-package-proof/worker-build.Cargo.lock
COPY artifacts.json smoke.py /opt/oasis7-package-proof/
ENV PATH=/opt/oasis7-package-python/bin:/opt/oasis7-worker/bin:/opt/oasis7-node26/bin:$PATH
ENV PYTHONNOUSERSITE=1
