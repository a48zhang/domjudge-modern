# 实测：由 DOMjudge 命令启动官方 iroh-relay

用锁定版本的 DOMjudge 启动命令 `domjudge-tunnel relay` 调用 [官方 iroh-relay 1.6.0](https://github.com/n0-computer/iroh/releases/tag/v1.6.0)。两端和服务仅监听回环地址。测试 TOML 使用 `[tls].cert_mode = "Manual"`、临时证书、显式 `relay_urls` 和 `access.allowlist`。测试禁用 Relay UDP 地址发现、指标端口和测试连接端的直连 UDP。

- 未列出的 EndpointId 完成 TLS 后收到 iroh 握手拒绝 `ServerDeniedAuth: not authorized`。
- 白名单中的 connector 与 venue 使用唯一的 Relay 路径，真实固定源站收到预期 URI 与 Host，返回 HTTP 200 和预期内容。

1 项测试通过。测试的 connector 与 venue 使用 Rust 库显式信任临时 CA；生产 CLI 的默认 CA 策略未改动。此次未请求公网证书、配置 DNS 或测试 ACME。

| 产物 | SHA-256 |
| --- | --- |
| 官方 Linux x86_64-musl 发布归档 | `273c04f3d7c1d6367276b6b08c84fc573c519233d3bfd6ae826d4b03e8d61167` |
| 归档中的实测 iroh-relay ELF | `7faa5928087ea7e4502f5ac68ef2927cc3e572d2495741d5109c43f4181fbeb9` |
| 实测 DOMjudge 启动器 ELF | `06dc41f9d274bb29cbc949d790519646eed1ba402f122b767162df82e687948f` |

## 复现

根据[官方发布资产摘要](https://github.com/n0-computer/iroh/releases/expanded_assets/v1.6.0)校验并解包 relay。Linux 测试机需提供 OpenSSL 与 `setsid`。

```bash
cargo build --locked -p domjudge-tunnel-app --bin domjudge-tunnel
DJ_TUNNEL_BIN="$PWD/target/debug/domjudge-tunnel" \
DJ_IROH_RELAY_BIN=/path/to/iroh-relay \
conformance/tunnel/run-relay-cli.sh
```

确认 `RELAY_CLI_AUTH_DENIED_UNLISTED_ID` 与 `RELAY_CLI_MANUAL_TLS_FIXED_ORIGIN_OK`。测试配置、私钥与进程均为临时资源。

## 上游 1.6.0 配置默认值

不填配置时 Relay 启用、访问默认开放，QUIC 地址发现默认关闭；启用指标功能的二进制默认运行指标服务。启用 TLS 时，默认 HTTP 和 HTTPS 端口分别为 80、443。正式部署按站点设置访问名单、监听范围、TLS 和指标地址。

## 版本化发布模板的 ACME 配置验收

[发布模板](../../apps/tunnel/relay-v1.6.0.toml.example)按上游 1.6.0 格式填写 `tls.hostname`、`tls.contact`、`tls.cert_dir`、`tls.prod_tls`，以及 Relay URL 和 EndpointId 白名单。上游在 `LetsEncrypt` 模式要求至少一个主机名及一个联系邮箱；CLI 自动给邮箱加 `mailto:`，因此配置中只填邮箱。公网证书验证采用 TLS-ALPN-01。

以下命令从已校验的发布压缩包生成本地部署目录，使用刚生成的 relay 运行探针。Python 需为 3.11 或更新版本，以解析 TOML。

```bash
apps/tunnel/stage-relay-v1.6.0.sh iroh-relay-v1.6.0-x86_64-unknown-linux-musl.tar.gz ./relay-bundle
python3 conformance/tunnel/relay-acme-config.py target/debug/domjudge-tunnel relay-bundle/iroh-relay
```

实际运行时，模板中的监听地址换成回环测试端口，证书缓存换成临时目录。通过上游的 `IROH_RELAY_ACME_URL` 覆盖，仅把 ACME 目录请求送到本地 HTTP 测试服务。上游 1.6.0 实际启动并绑定配置的两组 TCP 端口，收到本地目录的 503 响应；探针输出 `RELAY_ACME_TEMPLATE_OK`。本次未验证 ACME 服务的 HTTPS 信任、域名控制、挑战、签发或续期；独立的 Manual TLS 用例覆盖连接端到 Relay 的加密转发。
