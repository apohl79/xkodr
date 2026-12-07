FROM ubuntu:24.04 AS unpack

RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends unzip \
    && rm -rf /var/lib/apt/lists/*

COPY package.zip /tmp/package.zip

RUN mkdir -p /opt/xkodr \
    && unzip -q /tmp/package.zip -d /opt/xkodr \
    && chmod -R a-w /opt/xkodr/xkodr-resources/remote-agent/runtime \
    && chmod 0755 /opt/xkodr/bin/xkodr /opt/xkodr/bin/xkodr-remote-agentd /opt/xkodr/bin/xkodr-session \
    && ln -s bin/xkodr /opt/xkodr/xkodr

FROM ubuntu:24.04

RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends bubblewrap ca-certificates openssh-server procps tini \
    && rm -rf /var/lib/apt/lists/*

COPY --from=unpack /opt/xkodr /opt/xkodr

ENV XKODR_HOME=/root/.xkodr
ENV PATH=/opt/xkodr/bin:/opt/xkodr/xkodr-path:${PATH}

RUN printf '%s\n' '#!/bin/sh' \
        'exec /opt/xkodr/xkodr-resources/remote-agent/runtime/python/bin/python3 -B "$@"' \
        > /usr/local/bin/python3 \
    && chmod 0755 /usr/local/bin/python3 \
    && mkdir -p "$XKODR_HOME/remote-agent" "$XKODR_HOME/packages/standalone/releases" "$XKODR_HOME/secrets" \
    && touch "$XKODR_HOME/auth.json" \
    && ln -s /opt/xkodr "$XKODR_HOME/packages/standalone/current" \
    && chmod 0700 "$XKODR_HOME/remote-agent" \
    && chmod 0600 "$XKODR_HOME/auth.json"

ENTRYPOINT ["/usr/bin/tini", "--"]
CMD ["sleep", "infinity"]
