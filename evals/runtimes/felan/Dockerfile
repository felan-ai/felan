# syntax=docker/dockerfile:1
FROM node:22.23.4-trixie-slim@sha256:2117f713a417f3aff682ac8f5bc2ebbdf1beed51f36e67ab1e0fd3866b6d2d8f

ARG PNPM_VERSION=9.15.5
ARG RTK_VERSION=0.45.0
ARG RTK_INSTALLER_COMMIT=b34be37caf3796b69a50952a28e60e32b5daad43
ARG RTK_INSTALLER_SHA256=d6eb73a772903e13ff34ee1be8a8b24e896ba9a978f20d2279a08b4083ea6f77
ARG PYTHON_VERSION=3.13.5-1
ARG PYTHON_RUNTIME_VERSION=3.13.5-2+deb13u5
ARG MARKITDOWN_VERSION=0.1.7
ARG MARKITDOWN_REQUIREMENTS_SHA256=6d056a163bddf462923e1416f8203e8e70d495a65ffa2c9e47da067cabf14df7
ARG CA_CERTIFICATES_VERSION=20250419+deb13u1
ARG CURL_VERSION=8.14.1-2+deb13u7
ARG GIT_VERSION=1:2.47.3-0+deb13u1
ARG RIPGREP_VERSION=14.1.1-1+b4

LABEL org.felan.evals.runtime="felan-v1"
LABEL org.felan.evals.rtk-version="${RTK_VERSION}"
LABEL org.felan.evals.markitdown-version="${MARKITDOWN_VERSION}"
LABEL org.felan.evals.markitdown-requirements-sha256="${MARKITDOWN_REQUIREMENTS_SHA256}"
LABEL org.felan.evals.ripgrep-version="${RIPGREP_VERSION}"

ENV RTK_TELEMETRY_DISABLED=1

RUN apt-get update \
  && apt-get install --yes --no-install-recommends \
    "ca-certificates=${CA_CERTIFICATES_VERSION}" \
    "curl=${CURL_VERSION}" \
    "git=${GIT_VERSION}" \
    "python3=${PYTHON_VERSION}" \
    "python3-venv=${PYTHON_VERSION}" \
    "python3.13=${PYTHON_RUNTIME_VERSION}" \
    "python3.13-venv=${PYTHON_RUNTIME_VERSION}" \
    "ripgrep=${RIPGREP_VERSION}" \
  && test "$(rg --version | head -n1)" = "ripgrep 14.1.1" \
  && rm -rf /var/lib/apt/lists/*

RUN npm install --global "pnpm@${PNPM_VERSION}" \
  && npm cache clean --force

COPY evals/runtimes/felan/markitdown-requirements.txt /tmp/markitdown-requirements.txt
RUN test "$(tr -d '\r' < /tmp/markitdown-requirements.txt | sha256sum | cut -d ' ' -f 1)" = "${MARKITDOWN_REQUIREMENTS_SHA256}" \
  && python3 -m venv /opt/markitdown \
  && /opt/markitdown/bin/pip install --no-cache-dir --require-hashes -r /tmp/markitdown-requirements.txt \
  && test "$(/opt/markitdown/bin/markitdown --version)" = "markitdown ${MARKITDOWN_VERSION}"

RUN curl --proto '=https' --tlsv1.2 --fail --silent --show-error --location \
    --max-filesize 65536 \
    "https://raw.githubusercontent.com/rtk-ai/rtk/${RTK_INSTALLER_COMMIT}/install.sh" \
    --output /tmp/install-rtk.sh \
  && printf '%s  %s\n' "${RTK_INSTALLER_SHA256}" /tmp/install-rtk.sh \
    | sha256sum --check --strict - \
  && RTK_VERSION="v${RTK_VERSION}" RTK_INSTALL_DIR=/usr/local/bin \
    /bin/sh /tmp/install-rtk.sh \
  && test "$(rtk --version)" = "rtk ${RTK_VERSION}" \
  && rm /tmp/install-rtk.sh

# The harness runs containers as the host UID/GID; the daemon resolves its account
# through the passwd database (os.userInfo), so that UID needs an entry.
ARG EVAL_UID=1000
ARG EVAL_GID=1000
RUN if ! getent passwd "${EVAL_UID}" >/dev/null; then \
    group="$(getent group "${EVAL_GID}" | cut -d: -f1)"; \
    if [ -z "${group}" ]; then groupadd --gid "${EVAL_GID}" felan-eval && group=felan-eval; fi; \
    useradd --uid "${EVAL_UID}" --gid "${group}" --create-home --home-dir /home/felan-eval --shell /bin/sh felan-eval; \
  fi

ENV PATH="/opt/markitdown/bin:${PATH}" \
    SHELL=/bin/bash

WORKDIR /workspace
