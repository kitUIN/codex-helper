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

async function run() {
  if (running) return
  running = true
  footer.hidden = el('detail').hidden = true
  el('overall').hidden = false
  progress(last.step === 4 ? last : initial)
  try {
    if (!listening) {
      await window.__TAURI__.event.listen('progress', ({ payload }) => progress(payload))
      listening = true
    }
    await invoke('setup')
  } catch (error) {
    running = false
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
el('close').onclick = () => current.close()
el('retry').onclick = run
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
  if (event.key === 'Escape' && (!running || last.step < 3)) current.close()
})
run()
