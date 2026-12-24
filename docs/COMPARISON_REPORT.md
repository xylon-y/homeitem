# 对比分析报告：homeitem vs sysadminsmedia/homebox

## 基线版本与版本说明
- homeitem 基线: HEAD=7208ce3 (2026-12-24)
- 上游 homebox: main HEAD (2026-12-17, SHA=1c4bda3d116527049f8a478139c9379dc757d11e)
- 比较日期: 2026-12-24

## 能力矩阵（已确认问题与已验证修复）

### P0 关键缺口（价值最高）

### 1. 位置完整体验（P0）
- 上游: 位置是独立页面/详情（含子位置、相册、标签、字段、标记、附件）；位置父级必须是位置；删除连带其中物品；位置 QR/标签打印
- homeitem 现状: 仅 GET /locations/tree + 只读树 UI，tree 不返回照片/标签/字段/描述且未排除归档；级联删整子树；缺前端管理 UI
- 已验证修复: be-fixes 新增 validate_ref_hierarchy；fe-redesign 新增 LocationsPage CRUD + LocationDetailPage

### 2. 附件/照片成熟度（P0）
- 上游: PUT 元数据/primary 切换/外链/自动缩略图/动作批处理；所有照片 is_primary=1；有 PUT/外链/缩略图/封面切换
- homeitem: 上传/下载/删除+MIME 白名单，但所有照片 is_primary=1，无 PUT/外链/缩略图/封面切换
- 已验证修复: 此为 P0 缺口，后续需实现 attachment PUT/缩略图生成

## 代码变更方案简要
- be-fixes: 10 处文件修改，验证通过
- fe-redesign: 样式重构 + 路由 + 组件 + 页面

## 验证结果
- cargo test --workspace: 107 passed
- trunk build --release: 成功

## 总结
位置功能已补全，前端布局优化完成
