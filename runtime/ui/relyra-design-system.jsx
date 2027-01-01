import React, { useLayoutEffect, useRef, useId } from 'react';

const glyphs = {
  check: <path d="m5 12 4 4L19 6"/>,
  arrow: <path d="m9 6 6 6-6 6"/>,
  back: <path d="m15 6-6 6 6 6"/>,
  cpu: <><rect x="6" y="6" width="12" height="12" rx="2"/><path d="M9 2v4m6-4v4M9 18v4m6-4v4M2 9h4m-4 6h4m12-6h4m-4 6h4"/><rect x="10" y="10" width="4" height="4" rx=".8"/></>,
  disk: <><rect x="3" y="5" width="18" height="14" rx="3"/><path d="M3 14h18m-14 3h.1m3 0h.1"/></>,
  terminal: <><rect x="3" y="5" width="18" height="14" rx="3"/><path d="m7 9 3 3-3 3m6 0h4"/></>,
};
export function Icon({name}) {
  return <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">{glyphs[name]}</svg>;
}
export function Button({variant='primary', className='', children, ...props}) {
  return <button type="button" className={variant+' '+className} {...props}>{children}</button>;
}
export function SegmentedControl({label, options, value, onChange, hidden=false, disabled=false}) {
  const name=useId();
  return <fieldset className="segmented-field" hidden={hidden} disabled={disabled}>
    <legend>{label}</legend>
    <div className="segmented-options" style={{gridTemplateColumns:"repeat("+options.length+",minmax(0,1fr))"}}>
      {options.map(([id,text])=><label key={id} className="segment">
        <input type="radio" name={name} value={id} checked={value===id}
          onChange={()=>onChange(id)} />
        <span>{text}</span>
      </label>)}
    </div>
  </fieldset>;
}
export function Title({children, description}) {
  return <><h1 className="title" id="step-title">{children}</h1>{description&&<p className="lede">{description}</p>}</>;
}
export function RelyraBrand() {
  return <span className="relyra-brand"><span className="re">ре</span>лира<span className="re">.</span></span>;
}
export function Wordmark({variant='hero',decorative=false}) {
  if(variant==='rail')return <div className="rail-title rail-brand" aria-hidden="true"><RelyraBrand/></div>;
  if(decorative)return <div className="hero wordmark" aria-hidden="true"><RelyraBrand/></div>;
  return <h1 className="hero wordmark" id="step-title"><RelyraBrand/></h1>;
}
export function BrandBackdrop() {
  return <div className="brand-backdrop" aria-hidden="true">
    <svg className="brand-outline-defs" width="0" height="0"><defs><filter id="relyra-outline" x="0%" y="0%" width="100%" height="100%" colorInterpolationFilters="sRGB"><feMorphology in="SourceGraphic" operator="dilate" radius="1" result="expanded"/><feComposite in="expanded" in2="SourceAlpha" operator="out"/></filter></defs></svg>
    <div className="brand-pattern-surface"><div className="brand-pattern">{Array.from({length:32},(_,row)=><div className="brand-pattern-row" key={row}>{Array.from({length:26},(_,col)=><span className={(row*7+col*3)%23===0?'brand-pattern-accent':undefined} key={col}>релира.</span>)}</div>)}</div></div>
  </div>;
}
export function PaseoBrand() {
  return <span className="paseo-brand">Paseo<img src="paseo-preview-icon.png" alt=""/></span>;
}
export function ExternalLink({href, children}) {
  return <a className="external-link" target="_blank" rel="noopener noreferrer" href={href}>{children} <span aria-hidden="true">↗</span></a>;
}
export function Choice({selected, title, description, onSelect, disabled=false, value}) {
  return <button type="button" className={'choice'+(selected?' selected':'')} aria-pressed={selected} disabled={disabled} onClick={onSelect} data-value={value}><span><strong>{title}</strong><small>{description}</small></span><i className="radio" aria-hidden="true"/></button>;
}
export function SelectField({label, value, options, onChange, disabled=false}) {
  return <label className="field">{label}<select value={value} onChange={e=>onChange(e.target.value)} disabled={disabled}>{options.map(option=><option key={option} value={option}>{option}</option>)}</select></label>;
}
export function FileField({label,id,value,onChange,placeholder,accept,disabled=false,buttonText='Выбрать файл…',children}) {
  const picker=useRef(null);
  return <div className="field"><label htmlFor={id}>{label}</label><div className="file-row"><input id={id} value={value} onChange={e=>onChange(e.target.value)} placeholder={placeholder} disabled={disabled}/><Button variant="secondary" className="file-pick" disabled={disabled} onClick={()=>picker.current?.click()}>{buttonText}</Button><input ref={picker} type="file" accept={accept} hidden aria-label={typeof label==='string'?label:'Выбрать файл'} onChange={e=>{const file=e.target.files?.[0];if(file)onChange(file.name);}}/></div>{children}</div>;
}
export function Slider({id,label,min,max,step=1,value,onChange,suffix='',endControl}) {
  return <div className="slider-row"><div className="slider-head"><label htmlFor={id}>{label}</label>{endControl??<output htmlFor={id}>{value}{suffix}</output>}</div><input id={id} type="range" min={min} max={max} step={step} value={value} onChange={e=>onChange(Number(e.target.value))}/><div className="range-labels"><span>{min}{suffix}</span><span>{max}{suffix}</span></div></div>;
}
export function InfoNote({title,children,className='disk-note'}) {
  return <div className={className}><span className="info-circle" aria-hidden="true">i</span><div>{title&&<strong>{title}</strong>}<p>{children}</p></div></div>;
}
export function CheckCard({title,description,checked,disabled,onChange,asset,value}) {
  const className=asset?'harness-card':'pack'+(disabled&&checked?' included':'');
  return <label className={className}><input type="checkbox" checked={checked} disabled={disabled} onChange={e=>onChange?.(e.target.checked)} data-option={value}/>{asset?<><span className="harness-art"><img src={asset} alt=""/></span><strong>{title}</strong><small>{description}</small></>:<span><strong>{title}</strong><small>{description}</small></span>}</label>;
}
export function Progress({value,label,id}) {
  if(!value)return null;
  return <div className={'progress transfer-progress'+(value===100?' transfer-complete':'')} data-progress={id}><div className="progress-meta"><span className="transfer-label">{label}</span><span className="transfer-percent">{value}%</span></div><div className="progress-track" role="progressbar" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={value}><div className="progress-fill" style={{width:value+'%'}}/></div></div>;
}
export function StatusRow({icon,title,description,status,ok}) {
  return <div className="row"><span className="icon"><Icon name={icon}/></span><div className="copy"><strong>{title}</strong><small>{description}</small></div><span className={'status'+(ok?' ok':'')}>{ok&&<Icon name="check"/>}{status}</span></div>;
}
export function Disclosure({open,onToggle,label,children,id='disclosure-content'}) {
  return <div className={'dep-details'+(open?' expanded':'')}><button type="button" className="dep-disclosure" aria-expanded={open} aria-controls={id} onClick={onToggle}><span className="info-circle" aria-hidden="true">i</span> {label}</button><div className="dep-reveal" id={id} aria-hidden={!open}><div className="dep-reveal-inner">{children}</div></div></div>;
}
/** The only page-transition motion is the shell's height. Inner content stays still. */
export function AnimatedCard({layoutKey,className='',children,...props}) {
  const ref=useRef(null), previous=useRef(null), motion=useRef(null);
  useLayoutEffect(()=>{
    const el=ref.current;
    if(!el)return;
    const running=motion.current?.playState==='running';
    const start=running?el.getBoundingClientRect().height:previous.current;
    motion.current?.cancel();
    motion.current=null;
    const end=el.getBoundingClientRect().height;
    previous.current=end;
    if(start!==null&&Math.abs(start-end)>1&&!matchMedia('(prefers-reduced-motion: reduce)').matches){
      const animation=el.animate([{height:start+'px'},{height:end+'px'}],{duration:280,easing:'cubic-bezier(.2,.8,.2,1)'});
      motion.current=animation;
      animation.onfinish=()=>{if(motion.current===animation){motion.current=null;previous.current=el.getBoundingClientRect().height;}};
    }
  },[layoutKey]);
  useLayoutEffect(()=>{
    const el=ref.current;
    if(!el)return;
    const observer=new ResizeObserver(()=>{if(motion.current?.playState!=='running')previous.current=el.getBoundingClientRect().height;});
    observer.observe(el);
    return ()=>{observer.disconnect();motion.current?.cancel();};
  },[]);
  return <section ref={ref} className={className} {...props}>{children}</section>;
}
