const note = document.getElementById("note");
try {
  const { default: init } = await import("./slm-web.js");
  await init({ module_or_path: "slm-web_bg.wasm" });
  note.textContent = "";
} catch (error) {
  console.error(error);
  note.textContent = "The web interface could not be loaded. If slm was built without it, run scripts/build-web.sh and install slm again.";
}
