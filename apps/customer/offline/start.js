// Goes to Mandi's pages once they can be reached. On a phone, 127.0.0.1 is the
// laptop, through `adb reverse` (README). Also named in tauri.conf.json and
// capabilities/default.json.
const MANDI = "http://127.0.0.1:8080/";
const say = document.getElementById("say");
const again = document.getElementById("again");

async function go() {
  again.hidden = true;
  say.textContent = "Connecting…";
  try {
    await fetch(MANDI, { mode: "no-cors", cache: "no-store", signal: AbortSignal.timeout(8000) });
    location.replace(MANDI);
  } catch {
    say.textContent = "Can't reach Mandi. Check your connection.";
    again.hidden = false;
  }
}

again.addEventListener("click", go);
go();
