const intro = document.querySelector('#intro')
if (intro) {
  const film = intro.querySelector('video')
  document.querySelector('#watch').addEventListener('click', event => {
    event.preventDefault()
    intro.showModal()
    film.play().catch(() => {})
  })
  intro.addEventListener('close', () => film.pause())
  document.querySelectorAll('video').forEach(player => player.addEventListener('play', () => {
    document.querySelectorAll('video').forEach(other => {
      if (other !== player) other.pause()
    })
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
}
