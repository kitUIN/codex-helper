const { invoke } = window.__TAURI__.core
const current = window.__TAURI__.window.getCurrentWindow()
const el = id => document.getElementById(id)
const footer = document.querySelector('footer')
const initial = { step: 0, detail: el('message').textContent, percent: 0 }
const titles = ['ChatGPT 配置助手', '正在准备 ChatGPT 桌面端', '正在获取 ChatGPT 配置', '正在保存 ChatGPT 配置', '正在启动 ChatGPT 桌面端', 'ChatGPT 配置完成']
let last = initial
let running = false
let listening = false
let timer
let lastUpdate
let backupTimer
let launchTimer

function showBackup(prompt) {
  clearInterval(backupTimer)
  el('backup-link').value = ''
  el('backup-note').hidden = true
  el('backup').hidden = !prompt
  el('status').hidden = !!prompt
  el('overall').hidden = !!prompt || !running
  if (!prompt) return
  el('product').textContent = prompt.product
  el('package-name').textContent = 'OpenAI.Codex 的 ' + prompt.arch + ' .msix 包'
  const deadline = Date.now() + prompt.seconds * 1000
  const tick = () => {
    const seconds = Math.max(0, Math.ceil((deadline - Date.now()) / 1000))
    el('remaining').textContent = Math.floor(seconds / 60) + ':' + String(seconds % 60).padStart(2, '0') + ' 后自动跳过'
  }
  tick()
  backupTimer = setInterval(tick, 1000)
  el('visit-backup').focus()
}

function backupNote(text) {
  el('backup-note').textContent = text
  el('backup-note').hidden = false
}

el('visit-backup').onclick = async () => {
  try {
    await navigator.clipboard.writeText(el('product').textContent)
    backupNote('商品 ID 已复制，验证后请复制安装包链接。')
  } catch {
    backupNote('请手动复制上方商品 ID。')
  }
  try {
    await invoke('open_backup_site')
  } catch {
    backupNote('请手动打开 https://store.rg-adguard.net/ 完成验证。')
  }
}

async function submitBackup(link) {
  try {
    await invoke('submit_backup_link', { link })
  } catch (error) {
    backupNote(typeof error === 'string' ? error : '未能提交，请重试。')
    el('backup-link').focus()
  }
}
el('skip-backup').onclick = () => submitBackup(null)
el('backup').onsubmit = event => {
  event.preventDefault()
  submitBackup(el('backup-link').value.trim())
}

function setStoreHint(node, text) {
  const label = 'Microsoft Store'
  const index = text.indexOf(label)
  if (index < 0) {
    node.textContent = text
    return
  }
  const link = document.createElement('button')
  link.type = 'button'
  link.className = 'store-link'
  link.textContent = label
  link.title = '打开 Microsoft Store 的下载和更新页面'
  link.setAttribute('aria-label', link.title)
  link.onclick = async () => {
    link.disabled = true
    el('store-error').hidden = true
    try {
      await invoke('open_store_downloads')
    } catch (error) {
      if (!link.isConnected || node.hidden) return
      el('store-error').textContent = typeof error === 'string' ? error : '请从开始菜单手动打开商店。'
      el('store-error').hidden = false
    } finally {
      link.disabled = false
    }
  }
  node.replaceChildren(text.slice(0, index), link, text.slice(index + label.length))
}

function showInstallTime(active) {
  el('detail').hidden = el('store-error').hidden = true
  if (!active) {
    clearInterval(timer)
    timer = undefined
    el('elapsed').hidden = true
    return
  }
  lastUpdate = performance.now()
  if (timer !== undefined) return
  const start = performance.now()
  const tick = () => {
    const seconds = Math.floor((performance.now() - start) / 1000)
    const time = [Math.floor(seconds / 60), seconds % 60].map(n => String(n).padStart(2, '0')).join(':')
    el('elapsed').textContent = ' · 安装已用时 ' + time
    if (last.store && el('detail').hidden && performance.now() - lastUpdate >= 30000) {
      setStoreHint(el('detail'), '商店暂未返回新进度，可在 Microsoft Store 的下载队列中查看。')
      el('detail').hidden = false
    }
  }
  tick()
  el('elapsed').hidden = false
  timer = setInterval(tick, 1000)
}

function progress(payload) {
  if (!running) return
  last = payload
  showInstallTime(payload.step === 1 && payload.percent >= 30)
  el('title').textContent = titles[payload.step]
  el('message').textContent = payload.detail
  el('progress').value = payload.percent
  el('percent').textContent = payload.percent + '%'
}

function showLanguageWarning() {
  running = false
  el('title').textContent = '配置已保存，中文界面可能暂时不可用'
  el('message').textContent = '无法确认 ab.chatgpt.com 可用。请检查网络后重试，或直接启动。'
  el('detail').textContent = '若仍显示英文，请在网络恢复后从系统托盘完全退出 ChatGPT，再重新打开。'
  el('overall').hidden = el('copy').hidden = true
  el('detail').hidden = footer.hidden = el('launch').hidden = false
  el('retry').textContent = '重新检查'
  el('retry').focus()
  const deadline = Date.now() + 15000
  const tick = () => {
    const left = Math.ceil((deadline - Date.now()) / 1000)
    if (left <= 0) return run(true)
    el('launch').textContent = '直接启动 (' + left + 's)'
  }
  tick()
  launchTimer = setInterval(tick, 1000)
}

async function run(skipLanguageCheck = false) {
  if (running) return
  running = true
  clearInterval(launchTimer)
  footer.hidden = el('detail').hidden = el('launch').hidden = true
  el('copy').hidden = false
  el('overall').hidden = false
  progress(last.step === 4 ? last : initial)
  try {
    if (!listening) {
      await window.__TAURI__.event.listen('backup-prompt', ({ payload }) => showBackup(payload))
      await window.__TAURI__.event.listen('progress', ({ payload }) => progress(payload))
      listening = true
    }
    const outcome = await invoke('setup', { skipLanguageCheck })
    if (outcome === 'LanguageOffline') showLanguageWarning()
  } catch (error) {
    running = false
    showBackup(null)
    showInstallTime(false)
    const launch = last.step === 4
    el('title').textContent = launch ? 'ChatGPT 启动失败' : 'ChatGPT 配置未完成'
    setStoreHint(el('message'), error?.message || '配置中断，请重试。')
    el('detail').textContent = error?.hint || '如需帮助，请复制错误信息并发送给管理员。'
    el('overall').hidden = true
    footer.hidden = el('detail').hidden = false
    el('copy').textContent = '复制错误信息'
    el('retry').textContent = launch ? '重试启动' : '重试'
    el('retry').focus()
  }
}
el('close').onclick = () => {
  clearInterval(launchTimer)
  current.close()
}
el('launch').onclick = () => run(true)
el('retry').onclick = () => run()
el('copy').onclick = async () => {
  try {
    await navigator.clipboard.writeText(el('message').textContent)
    el('copy').textContent = '已复制'
  } catch {
    getSelection().selectAllChildren(el('message'))
    el('copy').textContent = '按 Ctrl+C 复制'
  }
}
document.addEventListener('keydown', event => {
  if (event.key === 'Escape' && !el('backup').hidden) {
    event.preventDefault()
    submitBackup(null)
    return
  }
  if (event.key === 'Escape' && (!running || last.step < 3)) el('close').click()
})
run()
