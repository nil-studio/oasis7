FROM ghcr.io/nil-studio/oasis7/ci-rust-full-regression@sha256:2a86cc1409166de7dc2a62d174262ba9bd780df7b743b4288a3be46ab35ed0dc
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
