FROM ghcr.io/nil-studio/oasis7/ci-rust-full-regression@sha256:d673f5ff6fe58b0b5a6c838ba2d08925167457585bfe9299bf55228e6be738df
COPY docker/ci-base/workspace-support-fixture/service.py /opt/oasis7-support-fixture/service.py
COPY crates/oasis7_game_client/tests/fixtures/dev_test_local_linux.py /opt/oasis7-support-fixture/fixture.py
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y --no-install-recommends \
    && apt-get install -y --no-install-recommends libseccomp2 \
    && rm -rf /var/lib/apt/lists/* \
    && dpkg-query -W libseccomp2 \
    && /usr/bin/python3 -I -c 'import ctypes; ctypes.CDLL("libseccomp.so.2")' \
    && chmod 0444 /opt/oasis7-support-fixture/service.py /opt/oasis7-support-fixture/fixture.py
USER 0:1001
ENTRYPOINT ["/usr/bin/python3", "-I", "/opt/oasis7-support-fixture/service.py"]
