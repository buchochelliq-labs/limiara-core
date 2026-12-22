import {createContext, useContext, useEffect, useState} from 'react';
import {inDeviceShell} from './session';
import {createSpeechClient, type SpeechClient} from './speech';

/**
 * The shell's speech (ADR 0051 §2), or null where there is none: in a
 * browser no microphone is offered at all. Tests provide their own.
 */
export const SpeechContext = createContext<SpeechClient | null>(inDeviceShell() ? createSpeechClient() : null);

/** Whether each client recognises each language on the device, asked once. */
const asked = new WeakMap<SpeechClient, Map<string, Promise<boolean>>>();

/**
 * The shell's speech when it recognises `language` on this device, and
 * null otherwise, and until it answers: the microphone is then not shown.
 */
export function useSpeech(language: string): SpeechClient | null {
  const speech = useContext(SpeechContext);
  const [available, setAvailable] = useState<{client: SpeechClient; language: string} | null>(null);
  useEffect(() => {
    if (!speech) return;
    let current = true;
    let byLanguage = asked.get(speech);
    if (!byLanguage) {
      byLanguage = new Map();
      asked.set(speech, byLanguage);
    }
    let answer = byLanguage.get(language);
    if (!answer) {
      const languages = byLanguage;
      // A no is asked again next time: the member may download the language meanwhile.
      answer = speech.available(language).catch(() => false).then(yes => { if (!yes) languages.delete(language); return yes; });
      languages.set(language, answer);
    }
    void answer.then(yes => { if (current) setAvailable(yes ? {client: speech, language} : null); });
    return () => { current = false; };
  }, [speech, language]);
  return speech && available?.client === speech && available.language === language ? speech : null;
}
