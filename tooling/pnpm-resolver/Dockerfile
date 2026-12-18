ARG NODE_IMAGE=docker.io/library/node@sha256:da84d761a68a1237f1305159c7230fb84b9b8f9c1ad14b59be8042c853902a40
FROM ${NODE_IMAGE}
LABEL org.opencontainers.image.source="https://github.com/lhajoosten/upkeep-bot"
ARG PNPM_VERSION
ARG PNPM_SHA256
COPY package.tgz /tmp/pnpm.tgz
RUN echo "$PNPM_SHA256  /tmp/pnpm.tgz" | sha256sum -c - \
    && mkdir /opt/pnpm \
    && tar -xzf /tmp/pnpm.tgz -C /opt/pnpm --no-same-owner \
    && rm /tmp/pnpm.tgz \
    && test -x /opt/pnpm/pnpm \
    && ln -s /opt/pnpm/pnpm /usr/local/bin/pnpm \
    && test "$(pnpm --version)" = "$PNPM_VERSION"
