import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";

export default function App() {
  const [pong, setPong] = useState("");
  const [error, setError] = useState("");

  async function handlePing() {
    setError("");
    try {
      setPong(await invoke<string>("plugin:veyl-tunnel|ping"));
    } catch (err) {
      setPong("");
      setError(String(err));
    }
  }

  return (
    <main className="shell">
      <section className="card">
        <p className="eyebrow">veyl · Android</p>
        <h1>工程骨架已就绪</h1>
        <p className="note">A0-2 占位页。隧道与界面将在后续批次接入。</p>
        <button type="button" onClick={handlePing}>
          ping
        </button>
        {pong && <p className="note">Kotlin: {pong}</p>}
        {error && <p className="note">错误：{error}</p>}
      </section>
    </main>
  );
}
