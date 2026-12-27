const shot = document.querySelector('#shot')
if (shot) {
  const tabs = document.querySelectorAll('.switch button')
  tabs.forEach(tab => tab.addEventListener('click', () => {
    tabs.forEach(item => item.setAttribute('aria-pressed', String(item === tab)))
    shot.src = tab.dataset.src
    shot.alt = tab.dataset.alt
    document.querySelector('#full').href = document.querySelector('#zoom').href = tab.dataset.src
  }))
  const yes = document.querySelector('#yes')
  const no = document.querySelector('#no')
  const reset = document.querySelector('#reset')
  const result = document.querySelector('#result')
  const initial = result.textContent
  function decide(message) {
    result.textContent = message
    yes.hidden = no.hidden = true
    reset.hidden = false
    reset.focus({preventScroll:true})
  }
  yes.onclick = () => decide('Approved. The file now points to 8081. The proxy still needs a config check and reload.')
  no.onclick = () => decide('Rejected. The file still points to 8080. Ask the agent to confirm which port is listening.')
  reset.onclick = () => {
    result.textContent = initial
    yes.hidden = no.hidden = false
    reset.hidden = true
    yes.focus({preventScroll:true})
  }
  if (location.hash === '#episodes') location.replace('story.html#episodes')
}
document.querySelectorAll('video').forEach(player => player.addEventListener('play', () => {
  document.querySelectorAll('video').forEach(other => {
    if (other !== player) other.pause()
  })
}))
