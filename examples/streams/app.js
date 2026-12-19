const socket = path => new WebSocket("ws://" + location.host + path);

function watch(channel, id) {
  const root = document.getElementById(id);
  const status = root.querySelector("small");
  channel.onmessage = event => {
    root.querySelector("output").textContent = JSON.parse(event.data).seq;
    status.textContent = "Recebido às " + new Date().toLocaleTimeString("pt-BR");
  };
  channel.onerror = channel.onclose = () => {
    status.textContent = "Conexão interrompida";
  };
}

watch(socket("/relogio/ws"), "ws");
watch(new EventSource("/relogio/events"), "sse");

const echo = socket("/eco");
const button = document.querySelector("button");
const reply = document.getElementById("reply");
echo.onopen = () => { button.disabled = false; };
echo.onclose = () => {
  button.disabled = true;
  reply.textContent = "Conexão encerrada";
};
echo.onmessage = event => { reply.textContent = event.data; };
document.querySelector("form").onsubmit = event => {
  event.preventDefault();
  if (echo.readyState === WebSocket.OPEN) echo.send(document.getElementById("msg").value);
};
