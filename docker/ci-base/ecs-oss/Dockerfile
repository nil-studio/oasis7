FROM ghcr.io/nil-studio/oasis7/ci-api-runtime@sha256:b9b766fc1e9c994eb1146ae2a0922c122066922bf3b716fc1e0f931621fa8cfc AS api-base
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get upgrade -y --no-install-recommends \
    && rm -rf /var/lib/apt/lists/*

FROM api-base AS sdk-builder
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential python3-dev \
    && rm -rf /var/lib/apt/lists/*
COPY artifacts.json prepare.py /opt/oss-build/
RUN python3 /opt/oss-build/prepare.py fetch /tmp/oss-distributions
RUN --network=none python3 /opt/oss-build/prepare.py install /tmp/oss-distributions

FROM api-base AS ecs-oss-publisher
COPY --from=sdk-builder /opt/oasis7-oss /opt/oasis7-oss
COPY artifacts.json smoke.py /opt/oasis7-oss-proof/
ENV PATH=/opt/oasis7-oss/bin:$PATH
ENV PYTHONNOUSERSITE=1
