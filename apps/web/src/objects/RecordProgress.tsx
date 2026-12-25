import {useContext, useEffect, useRef, useState} from 'react';
import {activityStage, elapsedText, progressSince, type ActivityOffer} from '../device/activity';
import {ActivityContext} from '../device/activityContext';
import {useLanguage} from '../i18n';
import type {ObjectRecord} from './api';

/**
 * The time a record has been in progress, or in the state its plugin
 * declares before that, on its own page (ADR 0054 §2):
 * the same label and the same count the phone's lock screen shows, for a
 * record of an object whose plugin declares it. Which object, which values
 * mean "in progress" and which field holds the start all come from the
 * plugin's declaration through the device shell; nothing here knows what
 * the record is. Where there is no declaration, or outside the device
 * app, nothing is shown.
 */
export function RecordProgress({object, record}: {object: string; record: ObjectRecord}) {
  const client = useContext(ActivityContext);
  const {language} = useLanguage();
  const [offer, setOffer] = useState<ActivityOffer>();
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!client) return;
    const controller = new AbortController();
    // A read that failed shows no timer; the page itself is unaffected.
    void client.state(language, controller.signal).then(state => {
      if (!controller.signal.aborted) setOffer(state.activities.find(item => item.object === object));
    }, () => undefined);
    return () => controller.abort();
  }, [client, language, object]);
  // A start in the future counts from the moment it was first shown, and
  // keeps counting from there, as on the lock screen.
  const first = useRef({key: '', at: 0});
  let since: number | undefined;
  const stage = offer && activityStage(offer, record.values);
  if (offer && stage) {
    const key = JSON.stringify([offer.id, record.id, record.values[offer.whenField], record.values[stage.sinceField]]);
    if (first.current.key !== key) first.current = {key, at: Date.now()};
    since = progressSince(offer, record.values, first.current.at);
  }
  const running = since !== undefined;
  useEffect(() => {
    if (!running) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [running]);
  if (!stage || since === undefined) return null;
  // A timer is not announced as it counts: a screen reader reads it on demand.
  return <p className="record-progress" role="timer" aria-live="off" aria-atomic="true">
    <span className="record-progress__label">{stage.label}</span>
    <time className="record-progress__time" dateTime={new Date(since).toISOString()}>{elapsedText(now - since)}</time>
  </p>;
}
