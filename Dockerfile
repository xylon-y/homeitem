# ---------- 阶段 1: 后端构建 (rust-embed 打包前端产物) ----------
# 前端产物由本机 trunk build --release 预构建并随源码提供（dist/ 已放行于 .dockerignore），
# 避免容器内 rust 版本与 trunk 0.22 的 rustc>=1.96 要求冲突。
FROM rust:1.99-slim AS backend-builder
# openssl-sys 需要 pkg-config + libssl-dev（rust slim 镜像默认不含）
RUN apt-get update  && apt-get install -y --no-install-recommends pkg-config libssl-dev  && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY Cargo.toml Cargo.lock /build/
COPY crates/common /build/crates/common
COPY crates/backend /build/crates/backend
COPY crates/frontend /build/crates/frontend/
# 前端源码与 dist 产物已随上一步 COPY（rust-embed 编译期读取 dist）
RUN cargo build --release -p backend

# ---------- 阶段 2: 运行镜像 (debian-slim, 非 root) ----------
FROM debian:bookworm-slim
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates curl \
 && rm -rf /var/lib/apt/lists/*
# 非 root 运行
RUN useradd --system --create-home --home-dir /app --uid 10001 homeitem
WORKDIR /app
COPY --from=backend-builder /build/target/release/backend /app/backend
# 数据卷：SQLite 数据库 + 附件上传目录
RUN mkdir -p /data/uploads && chown -R homeitem:homeitem /app /data
VOLUME ["/data"]
ENV HOMEITEM_DB_PATH=/data/homeitem.db \
    HOMEITEM_UPLOAD_DIR=/data/uploads \
    HOMEITEM_LISTEN_ADDR=0.0.0.0:7745
USER homeitem
EXPOSE 7745
HEALTHCHECK --interval=30s --timeout=3s --start-period=5s \
  CMD curl -fsS http://127.0.0.1:7745/api/v1/health || exit 1
ENTRYPOINT ["/app/backend"]
