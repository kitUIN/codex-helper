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

function showInstallTime(active) {
  el('detail').hidden = true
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
    if (last.percent < 43 && el('detail').hidden && performance.now() - lastUpdate >= 30000) {
      el('detail').textContent = '商店暂未返回新进度，可在 Microsoft Store 的下载队列中查看。'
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
    el('message').textContent = error?.message || '配置中断，请重试。'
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
