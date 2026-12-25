;(() => {
  const invoke = (command, data) => window.__TAURI__.core.invoke(command, data)
  const panel = $('updatePanel')
  const button = $('updates')
  const install = $('upgrade')
  const later = $('later')
  const bar = $('download')
  let pending
  let checking = false
  let installing = false
  let explicit = false
  const size = bytes => (bytes / 1048576).toFixed(1) + ' MiB'

  function show(title, message, action) {
    $('updateTitle').textContent = title
    $('updateMessage').textContent = message
    install.hidden = !action
    install.textContent = action || ''
    later.textContent = pending ? '稍后' : '关闭'
    panel.hidden = false
  }

  async function check(manual) {
    if (installing) return
    if (manual) {
      explicit = true
      show('正在检查更新', '正在读取 GitHub Releases…')
    }
    if (checking) return
    checking = true
    pending = null
    try {
      const info = await invoke('update_info')
      $('version').textContent = 'v' + info.version + (info.number ? ' · 构建 ' + info.number : '')
      if (!info.supported) {
        if (explicit) show('当前构建不支持更新', '请使用 GitHub Releases 中的 Windows 或 Linux 版本。')
        return
      }
      pending = await invoke('check_update')
      if (pending) {
        show('发现新版本 ' + pending.tag,
          size(pending.size) + ' · 校验通过后将自动重启，未导出的诊断报告会丢失。', '下载并升级')
      } else if (explicit) show('已是最新版本', '当前没有可用的新版本。')
    } catch (err) {
      if (explicit) show('检查更新失败', typeof err === 'string' ? err : '请稍后重试。', '重试')
    } finally {
      checking = false
      explicit = false
    }
  }

  button.onclick = () => check(true)
  later.onclick = () => { panel.hidden = true; explicit = false }
  install.onclick = async () => {
    if (installing || checking) return
    if (!pending) return check(true)
    if ($('run').disabled || !$('stopBatch').hidden || document.querySelector('dialog[open]')) {
      show('诊断进行中', '请在诊断完成后再升级。', '下载并升级')
      return
    }
    installing = true
    button.disabled = later.disabled = $('run').disabled = true
    document.querySelector('main').inert = true
    show('正在下载 ' + pending.tag, '准备下载，请保持应用打开。')
    bar.hidden = false
    bar.value = 0
    const timer = setInterval(async () => {
      try {
        const bytes = await invoke('update_progress')
        if (!installing) return
        bar.value = Math.min(100, 100 * bytes / pending.size)
        $('updateMessage').textContent = bytes >= pending.size
          ? '正在校验文件并启动新版…'
          : size(bytes) + ' / ' + size(pending.size) + ' · ' + Math.floor(bar.value) + '%'
      } catch { /* Installation result is authoritative. */ }
    }, 400)
    try {
      await invoke('install_update', {build: pending.build})
      show('升级完成', '新版已启动，正在关闭此窗口。')
    } catch (err) {
      button.disabled = later.disabled = $('run').disabled = false
      document.querySelector('main').inert = false
      show('升级失败', typeof err === 'string' ? err : '请检查网络和程序目录权限。', '重新下载')
    } finally {
      clearInterval(timer)
      bar.hidden = true
      installing = false
    }
  }
  check(false)
})()
