# 局域网运行

在联网页面构建机运行 `deploy/package-lan.sh`，将压缩包及已下载的 PostgreSQL、MinIO 镜像转移到赛场。目标机器须与构建机器的架构和 libc 兼容。运行期不需要 npm 或 Vite。

1. 在赛场机器上启动本地 PostgreSQL 和 MinIO，或使用包内 Compose 文件。创建一个专用 MinIO bucket。Compose 默认只在回环地址公开两者。runner 在另一台机器时，将 MINIO_BIND_IP 设为存储机的赛场局域网 IP，并把 runner 的 DOJ_S3_ENDPOINT 指向该地址；PostgreSQL 仍只对控制面开放。
2. 控制面配置 `DATABASE_URL`、`DOJ_S3_ENDPOINT`、`DOJ_S3_REGION`、`DOJ_S3_BUCKET`、AWS 凭据、独立的 `DOMJUDGE_JWT_SECRET`。运行 `./domjudge-server migrate` 与 `./domjudge-server bootstrap-admin USERNAME`。后者从标准输入读取密码。
3. 使用 `DOMJUDGE_WEB_DIR=./web DOMJUDGE_BIND=0.0.0.0:9000 ./domjudge-server` 同时提供 React 页面及 API。配置赛场域名指向该机器。不启用跨网通联时可省略 tunnel。
4. 在有 cgroups v2 和 ioi/isolate 的 Linux 判题机，设置 `DOJ_SERVER_URL`、`DOJ_WORKER_ID`、`DOJ_WORKER_TOKEN` 和对象存储参数，运行 `./domjudge-runner`。在控制面登记判题机身份和槽位。runner 无数据库账号。

`domjudge-server cas-inventory <RFC3339_OLDER_THAN>` 从当前 PostgreSQL 与 S3 兼容存储生成只读盘点，输出引用数、候选对象键及占用字节。它使用同一套 `DATABASE_URL` 和 `DOJ_S3_*` 配置，无需启动 HTTP 服务。

由维护任务将控制面、题包导入和判题节点全部停写并排空后，可以运行 `domjudge-server cas-sweep-offline <RFC3339_OLDER_THAN> --writers-stopped`。此命令从实时数据库重算引用，在该维护窗口内清理旧的无引用对象。定时任务必须完整覆盖停写到清理结束的窗口；比赛运行期间使用只读盘点。

## 可选：单机托管模式与每周 CAS 回收

此模式使用同一台赛场机上的 systemd 控制面、判题机、PostgreSQL 和 MinIO。独立判题机部署继续使用只读盘点。托管模式的两项存储专用于该实例，凭据仅配置给这组服务和使用同一启动门的本机命令。控制面在维护窗口内停止接收 API 请求，包括赛题上传、导入和判题回传。

1. 将部署包放置在 `/opt/domjudge`。在 `/opt/domjudge/.env` 配置 Compose 的 `POSTGRES_PASSWORD`、`MINIO_IMAGE`、`MINIO_ROOT_USER` 和 `MINIO_ROOT_PASSWORD`。存储使用本地 Compose 项目 `domjudge-lan`；已有不同项目名的实例须把原数据迁入该项目的命名卷。启动命令如下，镜像须已导入。

   ```bash
   MINIO_BIND_IP=127.0.0.1 docker --host unix:///var/run/docker.sock compose \
     --project-name domjudge-lan --project-directory /opt/domjudge \
     --env-file /opt/domjudge/.env -f /opt/domjudge/compose.yaml \
     up -d --pull never --no-build postgres minio
   ```
2. 在 `/opt/domjudge/lan.env` 配置控制面和对象存储环境；`DATABASE_URL` 使用 `postgresql://domjudge:<URL 编码密码>@127.0.0.1:5432/domjudge`，不加连接选项；`DOJ_S3_ENDPOINT=http://127.0.0.1:39000`。在 `/opt/domjudge/runner.env` 配置本机 runner，指向同一 bucket 和回环 MinIO 地址。
3. 建立 `domjudge` 系统用户及同名组，并确认该用户可使用已配好的 ioi/isolate 与 cgroups v2。systemd 以该用户运行 core 和 runner，并为 runner 创建可写缓存 `/var/cache/domjudge-runner`。安装 unit：数据库迁移、管理员初始化以及会直接写库或写对象存储的维护脚本或 cron 命令，均用 `/opt/domjudge/lan-managed/writer <命令> [参数]` 运行。整个写入生命周期应由包装的前台命令持有同一个门。

   ```bash
   install -d -m 2770 -o root -g domjudge /var/lib/domjudge-lan/gates
   install -m 644 /opt/domjudge/lan-managed/*.service /opt/domjudge/lan-managed/*.timer /etc/systemd/system/
   systemctl daemon-reload
   systemctl enable --now domjudge-lan-core.service domjudge-lan-runner.service
   ```
4. 将以下定时器作为局域网运维选项显式启用。默认按主机时区每周日 04:00 开启维护，回收 7 天前的旧孤儿对象。比赛期间可通过 systemd override 改到空闲窗口。

   ```bash
   systemctl enable --now domjudge-lan-cas-sweep.timer
   ```

定时任务关闭统一启动门，停止托管 core 和 runner，等待已准入的本机写命令退出。它停止并重建专用 PostgreSQL、MinIO 容器，以结束此前传输会话；已有命名卷保留。两个存储恢复就绪后，离线回收命令重新标记引用、列出并清理孤儿。回收结束或命令报错时释放启动门，恢复维护开始时在运行的 writer 单元。该定时器只随 LAN 包交付，FC 环境继续只读盘点。
