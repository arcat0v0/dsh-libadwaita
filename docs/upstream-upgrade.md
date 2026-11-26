# 上游 `@deepseek-ai/dsh` 升级流程

本文记录 bridge 对系统 dsh 的兼容要求与验证流程。

## 1. 当前兼容版本

Bridge 支持 `@deepseek-ai/dsh` `0.2.2-rc.5`。应用从 `PATH` 或 `DSH_BIN` 选择 dsh，并用 bridge 的 `engines.dsh` 核对版本。Bridge 通过 `peerDependencies` 共享宿主模块，用 `devDependencies` 编译和独立测试。受管 profile 在 bundle 列表中引用宿主的 `@deepseek-ai/dsh-base`。

## 2. 升级步骤

1. 通过 `npm view @deepseek-ai/dsh dist-tags --json` 核对待验证版本，并将该版本单独安装到测试环境。
2. 对照目标版本更新 `bridge/package.json` 的兼容声明、peer 和构建依赖，并用 `pnpm -C bridge install` 刷新锁文件。
3. 构建并检查 `bridge/dist/profile`。使用已安装的目标 dsh，在隔离的 `DSH_HOME` 中检查 profile 的 `--dump-config` 输出，确认应用所需的服务和覆盖项仍可用。
4. 将测试用 dsh 放在 `PATH` 中，或通过 `DSH_BIN` 指定，运行 `bash scripts/ci.sh`。验证真实 dsh 的握手、会话、账号 callback 与重启后的凭据读取。
5. 将通过验证的版本写入 README 与协议文档。

6. **提交**：`⬆️ chore(deps): bump @deepseek-ai/dsh to <version>`，只暂存版本、锁文件与受影响文档。若因上游破坏性变更导致测试失败，不得强行 bump；撤回临时改动、保持仓库锁定版本，并记录确切断点与下一步。

## 3. 在锁定版本 `0.2.2-rc.1` 上的实跑记录（2026-11-06）

工作目录：仓库根目录；隔离 profile：`/tmp/dsh-upgrade-check/dsh-home`。

实际执行的命令与结果：

```sh
# 1. 版本查询
npm view @deepseek-ai/dsh version        # 0.2.2-rc.1
npm view @deepseek-ai/dsh dist-tags --json
# {"latest":"0.2.2-rc.1","alpha":"0.2.2-alpha.3","next":"0.2.2-rc.1"}
# -> 与锁定版本一致，无需 bump

# 2. 行 id / patch 组合比对
bridge/node_modules/.bin/dsh --profile libadwaita --dump-config
# exit=0，stderr 为空，输出 386 行
```

`--dump-config` 观察到的关键行（行号取自本次输出）：

```text
# == @deepseek-ai/dsh-base, patched by <profile>/cordis.patch.yml
- id: hmr
  name: '@deepseek-ai/dsh-hmr'
  disabled: true
  config:
    root: []
...
# == @deepseek-ai/dsh-base, patched by <profile>/cordis.patch.yml
- id: credentials
  name: '@deepseek-ai/dsh-credentials-local'
  disabled: true
...
- id: llm-deepseek
  name: '@deepseek-ai/dsh-llm-deepseek-api-key'
# == @dsh-libadwaita/bridge
- id: tool-ask-user
- id: file-reference-local
- id: workspace
- id: message-feedback
- id: bridge-credentials
- id: bridge
```

结论：行 id `hmr`、`credentials`、`llm-deepseek` 与设计文档记录一致，未被上游重命名；profile patch 正确覆盖 `hmr` 与 `credentials`；bridge bundle 的六行 patch 正常追加在 `dsh-base` 之后。

测试结果：

| 命令 | 结果 |
| --- | --- |
| `pnpm -C bridge typecheck` | PASS |
| `pnpm -C bridge build` | PASS |
| `pnpm -C bridge test` | 37 tests，37 pass，0 fail |
| `pnpm -C bridge lint` | PASS |
| `cargo test --manifest-path app/Cargo.toml` | 61 pass，0 fail |
| `bash scripts/ci.sh` | 全部 7 项检查通过 |

因此升级流程在当前锁定版本上可执行、可复现；后续上游发版时按第 2 节执行即可，重点检查 `--dump-config` 的三个行 id 与 bridge patch 追加位置。
