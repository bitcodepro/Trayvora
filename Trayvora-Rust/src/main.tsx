import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import VoiceReviewWindow from "./VoiceReviewWindow";
import FloatingVoiceAgent from "./FloatingVoiceAgent";
import { startLanguage } from "./i18n";

declare global {
  interface Window {
    __TRAYVORA_SURFACE__?: string;
  }
}

const surfaces = {
  "voice-review": VoiceReviewWindow,
  "floating-voice": FloatingVoiceAgent,
};
const label = window.__TRAYVORA_SURFACE__;
if (label) document.documentElement.dataset.surface = label;
const Surface =
  label === "voice-review" || label === "floating-voice"
    ? surfaces[label]
    : App;

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    <Surface />
  </React.StrictMode>,
);
void startLanguage();
