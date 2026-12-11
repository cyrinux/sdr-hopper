# syntax=docker/dockerfile:1
# Multi-stage image: rtl-sdr-blog librtlsdr, readsb, rtl_433 and sdr-hopper.
ARG DEBIAN=debian:bookworm-slim

FROM ${DEBIAN} AS build
ARG RTLSDR_REF=v1.3.6
ARG READSB_REF=v3.16.22
ARG RTL433_REF=25.12
RUN apt-get update && apt-get install -y --no-install-recommends \
      build-essential cmake ninja-build pkg-config git ca-certificates \
      libusb-1.0-0-dev libzstd-dev zlib1g-dev libmosquitto-dev procps \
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
ARG SRC=.
COPY ${SRC} /src/sdr-hopper
RUN cmake -S sdr-hopper -B sdr-hopper/build -G Ninja -DCMAKE_BUILD_TYPE=Release -DSDRH_WERROR=ON \
    && cmake --build sdr-hopper/build \
    && ctest --test-dir sdr-hopper/build --output-on-failure \
    && cmake --install sdr-hopper/build --prefix /usr/local
RUN mkdir -p /out/licenses/rtl-sdr /out/licenses/readsb /out/licenses/rtl_433 /out/licenses/sdr-hopper \
    && cp rtl-sdr/COPYING /out/licenses/rtl-sdr/ \
    && cp readsb/LICENSE /out/licenses/readsb/ \
    && cp rtl_433/COPYING /out/licenses/rtl_433/ \
    && cp sdr-hopper/LICENSE /out/licenses/sdr-hopper/ \
    && cp sdr-hopper/third_party/cjson/LICENSE /out/licenses/sdr-hopper/cJSON.LICENSE \
    && { echo "rtl-sdr-blog https://github.com/rtlsdrblog/rtl-sdr-blog $(git -C rtl-sdr rev-parse HEAD)"; \
         echo "readsb https://github.com/wiedehopf/readsb $(git -C readsb rev-parse HEAD)"; \
         echo "rtl_433 https://github.com/merbanan/rtl_433 $(git -C rtl_433 rev-parse HEAD)"; \
         echo "sdr-hopper https://github.com/cyrinux/sdr-hopper"; } > /out/SOURCES

FROM ${DEBIAN} AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends \
      libusb-1.0-0 libzstd1 zlib1g libmosquitto1 ca-certificates curl jq \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --user-group --no-create-home --shell /usr/sbin/nologin sdrh \
    && usermod -aG plugdev sdrh \
    && mkdir -p /run/readsb /var/lib/sdr-hopper \
    && chown sdrh:sdrh /run/readsb /var/lib/sdr-hopper
COPY --from=build /usr/local/lib/ /usr/local/lib/
COPY --from=build /usr/local/bin/ /usr/local/bin/
COPY --from=build /out/licenses/ /usr/share/licenses/
COPY --from=build /out/SOURCES /usr/share/licenses/SOURCES
RUN ldconfig && sdr-hopper --version && readsb --version && rtl_433 -V
# Needs read/write access to the dongle's /dev/bus/usb node: pass it with
# --device and, if its group is not plugdev, --group-add <gid>. Keep the
# state file under /var/lib/sdr-hopper ("state_file" in the config).
USER sdrh
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s \
    CMD curl -fsS http://127.0.0.1:8080/healthz || exit 1
ENTRYPOINT ["sdr-hopper"]
CMD ["--config", "/etc/sdr-hopper/config.json"]

# Test image for tests/e2e_sim.sh: docker build --target e2e -f docker/Dockerfile .
FROM runtime AS e2e
USER root
RUN apt-get update && apt-get install -y --no-install-recommends mosquitto mosquitto-clients python3 \
    && rm -rf /var/lib/apt/lists/*
COPY tests/e2e_sim.sh /usr/local/bin/e2e_sim.sh
USER sdrh
ENTRYPOINT ["/usr/local/bin/e2e_sim.sh"]
CMD []

# Default target: the runtime image.
FROM runtime
