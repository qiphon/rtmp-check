# RTMP Check 项目约定

在 `qiphon/rtmp-check` 开发、修复、提交、推送或检查构建时，先阅读并执行仓库内的 [rtmp-check-actions](.agents/skills/rtmp-check-actions/SKILL.md)。如有同名个人技能，本项目采用仓库内的流程和时间设置。

复杂任务默认采用[多 Agent 协作](.agents/skills/rtmp-check-actions/SKILL.md#多-agent-协作)。主 Agent 按模块划分职责和文件范围，安排并行开发与交叉审查。简单任务由主 Agent 直接完成。

主 Agent 负责整合改动和完整验证。除非用户另有要求，测试通过后仅由主 Agent 自动提交并推送本次改动，以推送成功时间为起点，10 分钟后仅检查一次该提交触发的 GitHub Actions 构建。子 Agent 完成分工后向主 Agent 汇报，不单独提交、推送或安排构建检查。
