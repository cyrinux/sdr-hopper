# syntax=docker/dockerfile:1
# Multi-stage image: rtl-sdr-blog librtlsdr, readsb, rtl_433 (pinned stock
# releases), the tar1090 web map (pinned commit) and sdr-hopper (Rust,
# librtlsdr linked statically).
ARG DEBIAN=debian:bookworm-slim
ARG RUST=rust:1.99-slim-bookworm

FROM ${RUST} AS build
ARG RTLSDR_REF=v1.3.6
ARG READSB_REF=v3.16.22
ARG RTL433_REF=25.12
# tar1090 has no release tags: pinned by commit (Renovate tracks master).
ARG TAR1090_REF=9e1b6a48dcb7c4104f3f967f808df45e8f53d44c
# Optional aircraft database (wiedehopf/tar1090-db commit). Empty: not
# bundled, since that repository carries no licence.
ARG TAR1090_DB_REF=
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential cmake ninja-build pkg-config git ca-certificates \
      libusb-1.0-0-dev libzstd-dev zlib1g-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /src
RUN git clone --depth 1 --branch ${RTLSDR_REF} https://github.com/rtlsdrblog/rtl-sdr-blog.git rtl-sdr \
    && cmake -S rtl-sdr -B rtl-sdr/build -G Ninja -DCMAKE_BUILD_TYPE=Release \
       -DDETACH_KERNEL_DRIVER=ON -DINSTALL_UDEV_RULES=OFF -DCMAKE_INSTALL_PREFIX=/usr/local \
    && cmake --build rtl-sdr/build && cmake --install rtl-sdr/build \
    && ldconfig
RUN git clone --depth 1 --branch ${READSB_REF} https://github.com/wiedehopf/readsb.git readsb \
    && make -C readsb -j"$(nproc)" DISABLE_INTERACTIVE=yes \
    && install -m 0755 readsb/readsb /usr/local/bin/readsb
RUN git clone --depth 1 --branch ${RTL433_REF} https://github.com/merbanan/rtl_433.git rtl_433 \
    && cmake -S rtl_433 -B rtl_433/build -G Ninja -DCMAKE_BUILD_TYPE=Release \
       -DENABLE_RTLSDR=ON -DENABLE_SOAPYSDR=OFF -DENABLE_OPENSSL=OFF -DBUILD_TESTING=OFF \
       -DCMAKE_INSTALL_PREFIX=/usr/local \
    && cmake --build rtl_433/build && cmake --install rtl_433/build
RUN fetch() { mkdir "$2" && git -C "$2" init -q && git -C "$2" remote add origin "$1" \
        && git -C "$2" fetch -q --depth 1 origin "$3" && git -C "$2" checkout -q FETCH_HEAD; } \
    && fetch https://github.com/wiedehopf/tar1090.git tar1090 "${TAR1090_REF}" \
    && if [ -n "${TAR1090_DB_REF}" ]; then \
         fetch https://github.com/wiedehopf/tar1090-db.git tar1090-db "${TAR1090_DB_REF}"; fi
ARG SRC=.
COPY ${SRC} /src/sdr-hopper
RUN sh sdr-hopper/docker/tar1090/build.sh tar1090 sdr-hopper/docker/tar1090/config.js /out/tar1090 \
       "$( [ -d tar1090-db ] && echo tar1090-db || true )"
RUN cd sdr-hopper \
    && cargo test --release --locked --no-default-features \
    && RTLSDR_STATIC=1 RTLSDR_LIB_DIR=/usr/local/lib cargo build --release --locked \
    && install -m 0755 target/release/sdr-hopper /usr/local/bin/sdr-hopper
RUN mkdir -p /out/licenses/rtl-sdr /out/licenses/readsb /out/licenses/rtl_433 /out/licenses/sdr-hopper \
       /out/licenses/tar1090 \
    && cp rtl-sdr/COPYING /out/licenses/rtl-sdr/ \
    && cp readsb/LICENSE /out/licenses/readsb/ \
    && cp rtl_433/COPYING /out/licenses/rtl_433/ \
    && cp sdr-hopper/LICENSE /out/licenses/sdr-hopper/ \
    && cp tar1090/LICENSE /out/licenses/tar1090/ \
    && { echo "rtl-sdr-blog https://github.com/rtlsdrblog/rtl-sdr-blog $(git -C rtl-sdr rev-parse HEAD)"; \
         echo "readsb https://github.com/wiedehopf/readsb $(git -C readsb rev-parse HEAD)"; \
         echo "rtl_433 https://github.com/merbanan/rtl_433 $(git -C rtl_433 rev-parse HEAD)"; \
         echo "tar1090 https://github.com/wiedehopf/tar1090 $(git -C tar1090 rev-parse HEAD)"; \
         if [ -d tar1090-db ]; then \
           echo "tar1090-db https://github.com/wiedehopf/tar1090-db $(git -C tar1090-db rev-parse HEAD)"; fi; \
         echo "sdr-hopper https://github.com/cyrinux/sdr-hopper"; } > /out/SOURCES

FROM ${DEBIAN} AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends \
      libusb-1.0-0 libzstd1 zlib1g ca-certificates curl jq \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --user-group --no-create-home --shell /usr/sbin/nologin sdrh \
    && usermod -aG plugdev sdrh \
    && mkdir -p /run/readsb /var/lib/sdr-hopper \
    && chown sdrh:sdrh /run/readsb /var/lib/sdr-hopper
COPY --from=build /usr/local/lib/ /usr/local/lib/
COPY --from=build /usr/local/bin/ /usr/local/bin/
COPY --from=build /out/licenses/ /usr/share/licenses/
COPY --from=build /out/SOURCES /usr/share/licenses/SOURCES
# Static files of the web map, served by the daemon when http.web_dir
# points here (the add-on does; see docs).
COPY --from=build /out/tar1090/ /usr/share/tar1090/html/
RUN ldconfig && sdr-hopper --version && readsb --version && rtl_433 -V
# Needs read/write access to the dongle's /dev/bus/usb node: pass it with
# --device and, if its group is not plugdev, --group-add <gid>.
USER sdrh
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s \
    CMD curl -fsS http://127.0.0.1:8080/healthz || exit 1
ENTRYPOINT ["sdr-hopper"]
CMD ["--config", "/etc/sdr-hopper/config.json"]

# Home Assistant add-on image (ghcr.io/cyrinux/sdr-hopper-{arch}):
# docker build --target addon -f docker/Dockerfile .
# The Supervisor maps the dongle and /data with root ownership, so the add-on
# runs as root; the decoders get a scrubbed environment from the daemon.
FROM runtime AS addon
ARG ADDON_DIR=sdr_hopper
ARG BUILD_VERSION=dev
ARG BUILD_ARCH=unknown
LABEL io.hass.type="addon" io.hass.version="${BUILD_VERSION}" io.hass.arch="${BUILD_ARCH}" \
      org.opencontainers.image.source="https://github.com/cyrinux/sdr-hopper" \
      org.opencontainers.image.licenses="GPL-3.0-or-later"
USER root
COPY ${ADDON_DIR}/run.sh /run.sh
ENTRYPOINT ["/bin/sh", "/run.sh"]
CMD []

# Test image for tests/e2e_sim.sh: docker build --target e2e -f docker/Dockerfile .
FROM runtime AS e2e
USER root
RUN apt-get update && apt-get install -y --no-install-recommends mosquitto mosquitto-clients python3 \
    && rm -rf /var/lib/apt/lists/*
COPY tests/e2e_sim.sh /usr/local/bin/e2e_sim.sh
COPY tests/ingress_check.py /usr/local/bin/ingress_check.py
USER sdrh
ENTRYPOINT ["/usr/local/bin/e2e_sim.sh"]
CMD []

# Default target: the runtime image.
FROM runtime
