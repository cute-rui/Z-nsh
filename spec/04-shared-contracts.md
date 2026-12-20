# 共享契约：边车、档案、库与插件接口

> 适用范围：App 与桌面端共用的文件格式与接口。任何一端改动都要同步本文并升版本号。
> 版本：v2.0　日期：2026-12-20

---

## 1. 边车 `.nxs`（XMP）

与图像同目录、同主文件名，扩展名 `.nxs`。XMP 包，自定义命名空间 `nx`，要求第三方工具可读（标准字段用 `dc` / `xmp` / `photoshop` 命名空间）。

| 属性 | 类型 | 必填 | 含义 |
|---|---|---|---|
| `nx:schema` | 整数 | 是 | 结构版本，当前 `2` |
| `nx:editor` | 字符串 | 是 | 写入者（`产品名/版本`） |
| `nx:styleId` | 字符串 | 否 | 画质风格档案 id，指向 `color-profiles/<id>.json` |
| `nx:adjust` | JSON 字符串 | 否 | 参数集，见 §1.1 |
| `nx:crop` | 字符串 | 否 | `x,y,w,h,angle`（原图像素坐标） |
| `nx:rating` | 整数 0–5 | 否 | 星级 |
| `nx:label` | 整数 0–9 | 否 | 十个独立色标，0 有效。缺省表示无色标。拒绝旧颜色名称。 |
| `nx:protect` | 布尔 | 否 | 保护位 |
| `dc:subject` / `dc:rights` / `photoshop:Headline` | 标准 | 否 | 元数据，与第三方互通 |

同一目录中主文件名相同的 RAW 和 JPEG 共用一个 `.nxs`，主文件名按 ASCII 大小写折叠比较。两端在编辑区提示评级、色标和调整参数联动。保留已有边车文件名，新建时优先采用 JPEG 的主文件名。

### 1.1 `nx:adjust` 参数集（v1）

| 键 | 类型 | 说明 |
|---|---|---|
| `exposure` | number | EV，±5 |
| `contrast` / `highlights` / `shadows` | number | −100…100 |
| `whitePoint` / `blackPoint` | number | 0…100 |
| `curve` | array | 控制点 `[x,y]`，最多 16 个，单调 |
| `wb` | object | `{mode, temp, tint, gains[3]}` |
| `hue` / `saturation` | number | −100…100 |
| `lch` | array | 6 个色相区间的 `{h,m,c}` |
| `sharpen` | object | `{amount, radius, threshold}` |
| `nr` | object | `{method, mode, luma, chroma}` |
| `lens` | object | `{vignette, distortion, ca, fisheye}` |
| `local` | array | 局部调整项（控制点 / 渐变 / 径向 / 修复笔刷），每项含 `type`,`geometry`,`params` |
| `luts` | array | 用户 LUT 引用 `{path, mode, bypass}`，`mode` = `rgb`/`lab` |

### 1.2 读写规则

1. 读：未知属性与未知键**原样保留**，不得丢弃；结构版本高于当前实现时降级为只读并提示。
2. 写：先写临时文件再原子重命名；单文件上限 256 KB；不得写入绝对路径与凭据。
3. 冲突：边车与库内记录不一致时，以边车 mtime 较新者为准，并把差异写入 `event_log`。

---

## 2. 调整集 `.nxa`（JSON）

```json
{
  "schema": 1,
  "name": "婚礼-暖调",
  "styleId": "standard",
  "adjust": { "exposure": 0.3, "wb": { "mode": "custom", "temp": 5200 } },
  "createdAt": "2026-12-06T08:00:00Z"
}
```

`adjust` 的结构与边车 §1.1 完全一致，因此「套用调整集」= 用档案里的 `adjust` 覆盖当前参数集，可整体撤销。

---

## 3. 色彩档案 `color-profiles/<id>.json`

字段与精度要求见 [`03-color-engine.md`](<03-color-engine.md>)。要点：`bins` / `tone` / `matrix` / `lut3d{size,encoding,data}`；`size` 固定 65，`encoding` 固定 `srgb16`；档案随产品版本冻结，不得在线热改。

---

## 4. 索引库 `library.db`（桌面端）

| 表 | 关键列 | 用途 |
|---|---|---|
| `folder` | id, path, parent_id, mtime | 目录树与增量扫描 |
| `file` | id, folder_id, name, size, mtime, format, shot_at, width, height, sha1_head | 资产主表 |
| `album` | id, name, rule_json | 手动 / 规则相册 |
| `relation` | a_id, b_id, kind | RAW+JPEG 关联、堆叠、版本组 |
| `task` | id, kind, state, progress, error_code | 任务队列持久化 |
| `preset` | id, kind, payload_json | 预设（元数据 / 导出 / 键位） |

迁移规则：每个 schema 版本一个幂等迁移脚本；迁移前自动备份；不支持跨大版本降级。

---

## 5. 上传后端接口 `UploadTarget`

```ts
interface UploadTarget {
  readonly kind: 'ftp' | 'sftp' | 'http' | 's3' | 'cloud';
  probe(): Promise<Capabilities>;            // 能力探测：断点、限速、校验方式
  put(stream: ReadableStream, meta: PutMeta): Promise<PutResult>;
  resume(handle: string, offset: number): Promise<PutResult>;
  stat(handle: string): Promise<RemoteStat>;
  remove(handle: string): Promise<void>;
}
```

`PutMeta` = `{ name, size, sha256, contentType, tags }`。错误码统一为 `AUTH | NETWORK | RATE_LIMIT | QUOTA | CONFLICT | INTEGRITY | UNSUPPORTED`，队列层只按错误码决定重试策略：`AUTH` 走刷新凭据，`NETWORK` / `RATE_LIMIT` 指数退避，其余不重试。

硬性要求：SFTP 必须校验主机密钥并固定指纹；HTTP(S) 强制 TLS；明文 FTP 仅允许显式开启且不传凭据。

---

## 6. 相机侧协议要点

| 环节 | 约定 |
|---|---|
| 发现 | mDNS 服务类型 `_ptp._tcp`；BLE 广播作为近场发现补充 |
| 配对 | BLE 私有配置服务，服务基址 `0xDE00`；特征值分认证、网络配置（32 B SSID + 64 B 口令 + 1 B 模式）、确认三类；设备信息走标准服务 `0x180A` |
| 会话 | PTP over TCP；端口由连接配置给出（默认 15740），会话建立后先取能力再取事件 |
| 取流 | 两条路径：UVC（libusb 用户态 或 V4L2 内核）与 PTP LiveView；统一抽成 `FrameSource` |
| 私有码 | 录像状态等能力使用厂商私有操作码，按机型维护；未知码降级为「状态未知」 |

---

## 7. 版本策略

| 对象 | 版本位 | 兼容要求 |
|---|---|---|
| `.nxs` | `nx:schema` 整数 | 新写 v2 XMP，旧字符串色标不映射，未知高版本只读 |
| `.nxa` | `schema` 整数 | 同上 |
| `color-profiles` | 目录内附 `meta.json` 的 `revision` | 只升不改；旧档案可并存 |
| `library.db` | `PRAGMA user_version` | 幂等迁移，可回滚 |

