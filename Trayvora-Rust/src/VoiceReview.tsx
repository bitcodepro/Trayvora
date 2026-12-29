import { useEffect, useId, useRef, useState } from 'react';
import { AlertCircle, LoaderCircle, Mic, Send, X } from 'lucide-react';
import './voice-review.css';

export interface VoiceReviewRecord { id:string;text:string;targetLabel:string }
export interface VoiceReviewProps {
  review:VoiceReviewRecord;
  sendShortcut?:string;
  /** Parent resolves only when native accepts this exact review for dispatch. */
  onSend:(id:string,text:string)=>Promise<void>;
  onDiscard:(id:string)=>void|Promise<void>;
  sending?:boolean;
  error?:string;
}
export default function VoiceReview({review,sendShortcut,onSend,onDiscard,sending=false,error}:VoiceReviewProps) {
  const [text,setText]=useState(review.text);
  const [pending,setPending]=useState(false);
  const [operation,setOperation]=useState<'send'|'discard'>('send');
  const [localError,setLocalError]=useState('');
  const lock=useRef(false);
  const version=useRef(review.id);
  version.current=review.id;
  const input=useRef<HTMLTextAreaElement>(null);
  const uid=useId();
  useEffect(()=>{
    setText(review.text);setLocalError('');
    requestAnimationFrame(()=>{input.current?.focus();input.current?.select();});
  },[review.id]);
  const busy=sending||pending;
  async function send() {
    if(lock.current||sending||!text.trim())return;
    const id=review.id;
    lock.current=true;setPending(true);setOperation('send');setLocalError('');
    try {await onSend(id,text);}
    catch(reason){if(version.current===id)setLocalError(String(reason));}
    finally {lock.current=false;setPending(false);}
  }
  async function discard() {
    if(lock.current||sending)return;
    const id=review.id;
    lock.current=true;setPending(true);setOperation('discard');setLocalError('');
    try {await onDiscard(id);}
    catch(reason){if(version.current===id)setLocalError(String(reason));}
    finally {lock.current=false;setPending(false);}
  }
  const failure=localError||error;
  return <section className="voice-review" aria-labelledby={uid+'-title'} aria-busy={busy} onKeyDown={event=>{
    // Native owns configurable shortcut dispatch. Enter remains an ordinary newline.
    if(event.key==='Escape'){event.preventDefault();event.stopPropagation();void discard();}
  }}>
    <header className="voice-review-header"><span className="voice-review-icon" aria-hidden="true"><Mic size={17}/></span><div><h1 id={uid+'-title'}>Review dictation</h1><p title={review.targetLabel}>Send to <strong>{review.targetLabel}</strong></p></div><button type="button" className="voice-review-close" title="Discard (Escape)" aria-label="Discard dictation" disabled={busy} onClick={()=>void discard()}><X size={17}/></button></header>
    <label className="voice-review-label" htmlFor={uid+'-text'}>Your message</label>
    <textarea ref={input} id={uid+'-text'} value={text} onChange={event=>setText(event.target.value)} disabled={busy} placeholder="Review or edit the recognized text…" spellCheck aria-describedby={uid+'-hint'+(failure?' '+uid+'-error':'')}/>
    {failure&&<div className="voice-review-error" id={uid+'-error'} role="alert"><AlertCircle size={15}/><span>{failure}</span></div>}
    <footer className="voice-review-footer"><span id={uid+'-hint'} className="voice-review-hint">{busy?<span role="status"><LoaderCircle size={14}/>{operation==='discard'?'Discarding…':'Submitting…'}</span>:'Edit before sending · Esc to discard'}</span><div><button type="button" disabled={busy} onClick={()=>void discard()}>Discard</button><button type="button" className="voice-review-send" disabled={busy||!text.trim()} onClick={()=>void send()}><Send size={14}/>{failure&&operation==='send'?'Retry send':'Send'}{sendShortcut&&<kbd>{sendShortcut}</kbd>}</button></div></footer>
  </section>;
}
export { VoiceReview };
