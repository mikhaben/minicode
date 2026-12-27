pub const PLAYER_CSS: &str = r#"
*,*::before,*::after{box-sizing:border-box}
html,body{margin:0;width:100%;height:100%;overflow:hidden;user-select:none;-webkit-user-select:none;font-family:-apple-system,BlinkMacSystemFont,"SF Pro Text","Inter",sans-serif;color:#f5f6f8}
.stage{position:relative;width:100%;height:100%;background:var(--stage-bg);outline:none;overflow:hidden}
.stage.idle{cursor:none}
video{display:block;width:100%;height:100%;object-fit:contain;background:#0a0b0e}
.scrim{position:absolute;left:0;right:0;bottom:0;height:148px;background:linear-gradient(to top,rgba(0,0,0,0.72) 0%,rgba(0,0,0,0.32) 55%,rgba(0,0,0,0) 100%);pointer-events:none;transition:opacity 180ms ease}
.center-play{position:absolute;left:50%;top:50%;transform:translate(-50%,-50%) scale(1);width:64px;height:64px;border-radius:999px;border:1px solid rgba(255,255,255,0.22);background:rgba(16,18,22,0.72);-webkit-backdrop-filter:blur(20px) saturate(1.4);backdrop-filter:blur(20px) saturate(1.4);color:#ffffff;display:flex;align-items:center;justify-content:center;cursor:pointer;box-shadow:0 12px 32px rgba(0,0,0,0.45);transition:opacity 160ms ease,transform 160ms ease,background-color 120ms ease}
.center-play:hover{background:rgba(28,31,38,0.86);transform:translate(-50%,-50%) scale(1.05)}
.center-play:active{transform:translate(-50%,-50%) scale(0.96)}
.center-play.hidden{opacity:0;pointer-events:none;transform:translate(-50%,-50%) scale(0.92)}
.center-play svg{width:26px;height:26px;display:block}
.spinner{position:absolute;left:50%;top:50%;transform:translate(-50%,-50%);width:40px;height:40px;border-radius:999px;border:3px solid rgba(255,255,255,0.2);border-top-color:#ffffff;pointer-events:none;opacity:0;transition:opacity 140ms ease;animation:spin 750ms linear infinite}
.spinner.visible{opacity:1}
@keyframes spin{to{transform:translate(-50%,-50%) rotate(360deg)}}
.toast{position:absolute;left:50%;top:50%;transform:translate(-50%,-50%) scale(0.94);padding:8px 14px;border-radius:999px;border:1px solid rgba(255,255,255,0.16);background:rgba(16,18,22,0.78);-webkit-backdrop-filter:blur(16px);backdrop-filter:blur(16px);color:#ffffff;font-size:13px;font-weight:600;letter-spacing:-0.01em;font-variant-numeric:tabular-nums;pointer-events:none;opacity:0;transition:opacity 180ms ease,transform 180ms ease}
.toast.show{opacity:1;transform:translate(-50%,-50%) scale(1)}
.dock-wrap{position:absolute;left:16px;right:16px;bottom:14px;transition:opacity 180ms ease,transform 180ms ease}
.stage.idle .dock-wrap,.stage.idle .scrim{opacity:0;pointer-events:none}
.stage.idle .dock-wrap{transform:translateY(8px)}
.dock{display:flex;flex-direction:column;gap:6px;padding:10px 12px 9px;border-radius:14px;border:1px solid rgba(255,255,255,0.13);background:rgba(16,18,22,0.78);-webkit-backdrop-filter:blur(24px) saturate(1.5);backdrop-filter:blur(24px) saturate(1.5);box-shadow:0 12px 34px rgba(0,0,0,0.45)}
.seek{position:relative;width:100%;height:20px;display:flex;align-items:center;cursor:pointer;touch-action:none;outline:none}
.seek-track{position:relative;width:100%;height:4px;border-radius:999px;background:rgba(255,255,255,0.22);overflow:hidden;transition:height 120ms ease}
.seek:hover .seek-track,.seek.dragging .seek-track,.seek:focus-visible .seek-track{height:6px}
.seek-buf{position:absolute;left:0;top:0;bottom:0;width:0;background:rgba(255,255,255,0.34);border-radius:999px}
.seek-fill{position:absolute;left:0;top:0;bottom:0;width:0;background:var(--accent);border-radius:999px}
.seek-thumb{position:absolute;top:50%;left:0;width:13px;height:13px;border-radius:999px;background:#ffffff;box-shadow:0 1px 6px rgba(0,0,0,0.55);transform:translate(-50%,-50%) scale(0);transition:transform 120ms ease;pointer-events:none}
.seek:hover .seek-thumb,.seek.dragging .seek-thumb,.seek:focus-visible .seek-thumb{transform:translate(-50%,-50%) scale(1)}
.seek-tip{position:absolute;bottom:24px;left:0;transform:translateX(-50%);padding:3px 7px;border-radius:6px;border:1px solid rgba(255,255,255,0.14);background:rgba(12,14,18,0.92);color:#ffffff;font-size:11px;font-weight:500;font-variant-numeric:tabular-nums;white-space:nowrap;pointer-events:none;opacity:0;transition:opacity 100ms ease}
.seek-tip.visible{opacity:1}
.row{display:flex;align-items:center;justify-content:space-between;gap:8px;min-height:32px}
.group{display:flex;align-items:center;gap:4px;min-width:0}
.btn{appearance:none;border:0;background:transparent;color:rgba(245,246,248,0.92);height:32px;min-width:32px;padding:0 7px;border-radius:8px;display:inline-flex;align-items:center;justify-content:center;gap:5px;cursor:pointer;font-size:12px;font-weight:600;letter-spacing:-0.01em;font-variant-numeric:tabular-nums;transition:background-color 110ms ease,color 110ms ease}
.btn:hover{background:rgba(255,255,255,0.12);color:#ffffff}
.btn:active{background:rgba(255,255,255,0.18)}
.btn:focus-visible,.seek:focus-visible,.vol:focus-visible,.center-play:focus-visible,.speed-opt:focus-visible{outline:2px solid var(--accent);outline-offset:2px}
.btn svg{width:17px;height:17px;display:block;flex:none}
.btn-primary{background:rgba(255,255,255,0.12);color:#ffffff}
.btn-primary:hover{background:rgba(255,255,255,0.2)}
.vol-wrap{display:flex;align-items:center;gap:4px}
.vol{position:relative;width:76px;height:24px;display:flex;align-items:center;cursor:pointer;touch-action:none;outline:none;padding:0 6px}
.vol-rail{position:relative;width:100%;height:4px}
.vol-track{position:relative;width:100%;height:4px;border-radius:999px;background:rgba(255,255,255,0.22);overflow:hidden}
.vol-fill{position:absolute;left:0;top:0;bottom:0;width:100%;background:#ffffff;border-radius:999px}
.vol-thumb{position:absolute;top:50%;left:100%;width:11px;height:11px;border-radius:999px;background:#ffffff;box-shadow:0 1px 4px rgba(0,0,0,0.45);transform:translate(-50%,-50%);pointer-events:none}
.time{margin-left:6px;font-size:12px;font-weight:500;font-variant-numeric:tabular-nums;color:rgba(245,246,248,0.82);white-space:nowrap}
.speed-wrap{position:relative}
.speed-menu{position:absolute;right:0;bottom:56px;min-width:88px;padding:4px;border-radius:10px;border:1px solid rgba(255,255,255,0.14);background:rgba(18,20,25,0.94);-webkit-backdrop-filter:blur(22px) saturate(1.4);backdrop-filter:blur(22px) saturate(1.4);box-shadow:0 12px 28px rgba(0,0,0,0.52);display:flex;flex-direction:column;gap:2px;z-index:10}
.speed-menu[hidden]{display:none}
.speed-opt{appearance:none;border:0;background:transparent;color:rgba(245,246,248,0.86);height:28px;padding:0 10px;border-radius:6px;display:flex;align-items:center;justify-content:space-between;gap:10px;font-size:12px;font-weight:500;font-variant-numeric:tabular-nums;cursor:pointer;text-align:left}
.speed-opt:hover{background:rgba(255,255,255,0.12);color:#ffffff}
.speed-opt[aria-checked="true"]{background:rgba(255,255,255,0.16);color:#ffffff;font-weight:600}
.speed-opt .check{opacity:0;width:12px;height:12px}
.speed-opt[aria-checked="true"] .check{opacity:1}
@media (max-width:520px){.vol{width:52px}.dock-wrap{left:10px;right:10px;bottom:10px}}
@media (prefers-reduced-motion:reduce){.scrim,.center-play,.toast,.dock-wrap,.seek-track,.seek-thumb,.seek-tip,.btn{transition:none}.spinner{animation:none}}
"#;

pub const PLAYER_BODY: &str = r#"
<div id="stage" class="stage" tabindex="-1">
  <video id="video" autoplay playsinline preload="metadata"><source id="source" src="__SRC__" type="__MIME__"></video>
  <div class="scrim"></div>
  <div id="spinner" class="spinner" aria-hidden="true"></div>
  <button id="center-play" class="center-play hidden" type="button" aria-label="Play">
    <svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M8 5.5v13l11-6.5-11-6.5z"/></svg>
  </button>
  <div id="toast" class="toast" aria-live="polite"></div>
  <div id="controls" class="dock-wrap">
    <div class="dock">
      <div id="seek" class="seek" role="slider" tabindex="0" aria-label="Seek" aria-valuemin="0" aria-valuemax="0" aria-valuenow="0" aria-valuetext="0:00">
        <div class="seek-track"><div id="seek-buf" class="seek-buf"></div><div id="seek-fill" class="seek-fill"></div></div>
        <div id="seek-thumb" class="seek-thumb"></div>
        <div id="seek-tip" class="seek-tip">0:00</div>
      </div>
      <div class="row">
        <div class="group">
          <button id="btn-play" class="btn btn-primary" type="button" aria-label="Pause" title="Play/Pause (Space)"></button>
          <button id="btn-back" class="btn" type="button" aria-label="Skip back 10 seconds" title="Back 10s (J)">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/><text x="12" y="15.2" text-anchor="middle" fill="currentColor" stroke="none" font-size="7.4" font-weight="700">10</text></svg>
          </button>
          <button id="btn-fwd" class="btn" type="button" aria-label="Skip forward 10 seconds" title="Forward 10s (L)">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12a9 9 0 1 1-3-6.7L21 8"/><path d="M21 3v5h-5"/><text x="12" y="15.2" text-anchor="middle" fill="currentColor" stroke="none" font-size="7.4" font-weight="700">10</text></svg>
          </button>
          <div class="vol-wrap">
            <button id="btn-mute" class="btn" type="button" aria-label="Mute" title="Mute (M)"></button>
            <div id="volume" class="vol" role="slider" tabindex="0" aria-label="Volume" aria-valuemin="0" aria-valuemax="100" aria-valuenow="100" aria-valuetext="100%">
              <div class="vol-rail">
                <div class="vol-track"><div id="vol-fill" class="vol-fill"></div></div>
                <div id="vol-thumb" class="vol-thumb"></div>
              </div>
            </div>
          </div>
          <span id="time-readout" class="time">0:00 / --:--</span>
        </div>
        <div class="group">
          <div class="speed-wrap">
            <button id="btn-speed" class="btn" type="button" aria-label="Playback speed" aria-haspopup="menu" aria-expanded="false" title="Playback speed (< / >)">1×</button>
            <div id="speed-menu" class="speed-menu" role="menu" aria-label="Playback speed" hidden>
              <button class="speed-opt" type="button" role="menuitemradio" data-rate="0.5" aria-checked="false"><span>0.5×</span><svg class="check" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg></button>
              <button class="speed-opt" type="button" role="menuitemradio" data-rate="0.75" aria-checked="false"><span>0.75×</span><svg class="check" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg></button>
              <button class="speed-opt" type="button" role="menuitemradio" data-rate="1" aria-checked="true"><span>1×</span><svg class="check" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg></button>
              <button class="speed-opt" type="button" role="menuitemradio" data-rate="1.25" aria-checked="false"><span>1.25×</span><svg class="check" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg></button>
              <button class="speed-opt" type="button" role="menuitemradio" data-rate="1.5" aria-checked="false"><span>1.5×</span><svg class="check" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg></button>
              <button class="speed-opt" type="button" role="menuitemradio" data-rate="2" aria-checked="false"><span>2×</span><svg class="check" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3.5 8.5 6.5 11.5 12.5 4.5"/></svg></button>
            </div>
          </div>
          <button id="btn-fs" class="btn" type="button" aria-label="Enter fullscreen" title="Fullscreen (F)"></button>
        </div>
      </div>
    </div>
  </div>
</div>
"#;

pub const PLAYER_JS: &str = r#"
(function(){
  var stage=document.getElementById("stage"),
      v=document.getElementById("video"),
      s=document.getElementById("source"),
      controls=document.getElementById("controls"),
      spinner=document.getElementById("spinner"),
      centerPlay=document.getElementById("center-play"),
      toast=document.getElementById("toast"),
      seek=document.getElementById("seek"),
      seekBuf=document.getElementById("seek-buf"),
      seekFill=document.getElementById("seek-fill"),
      seekThumb=document.getElementById("seek-thumb"),
      seekTip=document.getElementById("seek-tip"),
      btnPlay=document.getElementById("btn-play"),
      btnBack=document.getElementById("btn-back"),
      btnFwd=document.getElementById("btn-fwd"),
      btnMute=document.getElementById("btn-mute"),
      vol=document.getElementById("volume"),
      volFill=document.getElementById("vol-fill"),
      volThumb=document.getElementById("vol-thumb"),
      timeEl=document.getElementById("time-readout"),
      btnSpeed=document.getElementById("btn-speed"),
      speedMenu=document.getElementById("speed-menu"),
      btnFs=document.getElementById("btn-fs");
  var RATES=[0.5,0.75,1,1.25,1.5,2];
  var ICONS={
    play:'<svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M7.5 5.2v13.6L19 12 7.5 5.2z"/></svg>',
    pause:'<svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><rect x="6.5" y="5.5" width="4" height="13" rx="1.1"/><rect x="13.5" y="5.5" width="4" height="13" rx="1.1"/></svg>',
    replay:'<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/></svg>',
    volHigh:'<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" fill="currentColor" stroke="none"/><path d="M15.5 8.5a5 5 0 0 1 0 7"/><path d="M18.8 5.8a9 9 0 0 1 0 12.4"/></svg>',
    volLow:'<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" fill="currentColor" stroke="none"/><path d="M15.5 8.5a5 5 0 0 1 0 7"/></svg>',
    volMute:'<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5" fill="currentColor" stroke="none"/><line x1="22" y1="9" x2="16" y2="15"/><line x1="16" y1="9" x2="22" y2="15"/></svg>',
    fsEnter:'<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 9V4h5"/><path d="M20 9V4h-5"/><path d="M4 15v5h5"/><path d="M20 15v5h-5"/></svg>',
    fsExit:'<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 4v5H4"/><path d="M15 4v5h5"/><path d="M9 20v-5H4"/><path d="M15 20v-5h5"/></svg>'
  };
  var lastVolume=1,scrubbing=false,wasPlayingBeforeScrub=false,draggingVol=false,hoverControls=false,isFullscreen=false,idleTimer=null,toastTimer=null,clickTimer=null;
  function post(payload){if(window.ipc)window.ipc.postMessage(typeof payload==="string"?payload:JSON.stringify(payload));}
  function fmt(sec){
    if(!isFinite(sec)||sec<0)return "--:--";
    var total=Math.floor(sec+0.0001),h=Math.floor(total/3600),m=Math.floor((total%3600)/60),sc=total%60;
    var p=function(n){return n<10?"0"+n:String(n);};
    return h>0?(h+":"+p(m)+":"+p(sc)):(m+":"+p(sc));
  }
  function showToast(text){
    toast.textContent=text;
    toast.classList.add("show");
    clearTimeout(toastTimer);
    toastTimer=setTimeout(function(){toast.classList.remove("show");},550);
  }
  function canHide(){
    return !v.paused&&!v.ended&&!scrubbing&&!draggingVol&&!hoverControls&&speedMenu.hidden&&!controls.contains(document.activeElement)&&v.readyState>=2;
  }
  function reveal(){
    stage.classList.remove("idle");
    clearTimeout(idleTimer);
    if(canHide())idleTimer=setTimeout(function(){if(canHide())stage.classList.add("idle");},2400);
  }
  function syncPlay(){
    var ended=v.ended||(isFinite(v.duration)&&v.duration>0&&v.currentTime>=v.duration-0.05&&v.paused);
    if(ended){
      btnPlay.innerHTML=ICONS.replay;
      btnPlay.setAttribute("aria-label","Replay");
      centerPlay.innerHTML=ICONS.replay;
      centerPlay.setAttribute("aria-label","Replay");
      centerPlay.classList.remove("hidden");
    }else if(v.paused){
      btnPlay.innerHTML=ICONS.play;
      btnPlay.setAttribute("aria-label","Play");
      centerPlay.innerHTML=ICONS.play;
      centerPlay.setAttribute("aria-label","Play");
      centerPlay.classList.remove("hidden");
    }else{
      btnPlay.innerHTML=ICONS.pause;
      btnPlay.setAttribute("aria-label","Pause");
      centerPlay.classList.add("hidden");
    }
    reveal();
  }
  function syncTime(){
    var dur=isFinite(v.duration)&&v.duration>0?v.duration:0;
    var cur=isFinite(v.currentTime)?Math.max(0,Math.min(dur||v.currentTime,v.currentTime)):0;
    var pct=dur>0?(cur/dur)*100:0;
    seekFill.style.width=pct+"%";
    seekThumb.style.left=pct+"%";
    timeEl.textContent=fmt(cur)+" / "+(dur>0?fmt(dur):"--:--");
    seek.setAttribute("aria-valuemax",String(Math.round(dur)));
    seek.setAttribute("aria-valuenow",String(Math.round(cur)));
    seek.setAttribute("aria-valuetext",fmt(cur)+(dur>0?(" of "+fmt(dur)):""));
    if(dur>0&&v.buffered&&v.buffered.length>0){
      var end=v.buffered.end(v.buffered.length-1);
      seekBuf.style.width=Math.min(100,(end/dur)*100)+"%";
    }
  }
  function syncVolume(){
    var eff=v.muted?0:v.volume;
    var pct=Math.round(eff*100);
    volFill.style.width=pct+"%";
    volThumb.style.left=pct+"%";
    btnMute.innerHTML=eff<=0.001?ICONS.volMute:(eff<0.5?ICONS.volLow:ICONS.volHigh);
    btnMute.setAttribute("aria-label",v.muted||eff<=0.001?"Unmute":"Mute");
    vol.setAttribute("aria-valuenow",String(pct));
    vol.setAttribute("aria-valuetext",pct+"%");
  }
  function syncSpeed(){
    var r=v.playbackRate;
    btnSpeed.textContent=r+"×";
    var opts=speedMenu.querySelectorAll(".speed-opt");
    for(var i=0;i<opts.length;i++){
      opts[i].setAttribute("aria-checked",Math.abs(parseFloat(opts[i].getAttribute("data-rate"))-r)<0.01?"true":"false");
    }
  }
  function syncFullscreen(active){
    isFullscreen=!!active;
    document.documentElement.classList.toggle("is-fs",isFullscreen);
    btnFs.innerHTML=isFullscreen?ICONS.fsExit:ICONS.fsEnter;
    btnFs.setAttribute("aria-label",isFullscreen?"Exit fullscreen":"Enter fullscreen");
  }
  window.__minicodeSetFullscreen=syncFullscreen;
  function closeSpeed(){speedMenu.hidden=true;btnSpeed.setAttribute("aria-expanded","false");reveal();}
  function setRate(r,announce){
    v.playbackRate=r;
    syncSpeed();
    if(announce)showToast(r+"×");
  }
  function togglePlay(announce){
    if(v.ended){v.currentTime=0;}
    if(v.paused){
      var p=v.play();
      if(p&&p.catch)p.catch(function(){});
      if(announce)showToast("Play");
    }else{
      v.pause();
      if(announce)showToast("Pause");
    }
    syncPlay();
  }
  function seekTo(sec){
    var dur=isFinite(v.duration)&&v.duration>0?v.duration:0;
    if(dur<=0)return;
    v.currentTime=Math.max(0,Math.min(dur,sec));
    syncTime();
  }
  function skip(delta){
    var dur=isFinite(v.duration)&&v.duration>0?v.duration:0;
    if(dur<=0)return;
    seekTo(v.currentTime+delta);
    showToast((delta>0?"+":"")+delta+"s");
    reveal();
  }
  function toggleMute(announce){
    if(v.muted||v.volume<=0.001){
      v.muted=false;
      v.volume=lastVolume>0.05?lastVolume:0.8;
      if(announce)showToast("Unmuted");
    }else{
      lastVolume=v.volume;
      v.muted=true;
      if(announce)showToast("Muted");
    }
    syncVolume();
    reveal();
  }
  function setVolumeRatio(ratio,announce){
    var clamped=Math.max(0,Math.min(1,ratio));
    v.volume=clamped;
    v.muted=clamped<=0.001;
    if(clamped>0.05)lastVolume=clamped;
    syncVolume();
    if(announce)showToast(Math.round(clamped*100)+"%");
    reveal();
  }
  function ratioFromEvent(el,ev){
    var rect=el.getBoundingClientRect();
    if(rect.width<=0)return 0;
    return Math.max(0,Math.min(1,(ev.clientX-rect.left)/rect.width));
  }
  function updateSeekTip(ev){
    var dur=isFinite(v.duration)&&v.duration>0?v.duration:0;
    if(dur<=0){seekTip.classList.remove("visible");return;}
    var rect=seek.getBoundingClientRect();
    var r=ratioFromEvent(seek,ev);
    var px=Math.max(22,Math.min(rect.width-22,r*rect.width));
    seekTip.style.left=px+"px";
    seekTip.textContent=fmt(r*dur);
    seekTip.classList.add("visible");
  }
  seek.addEventListener("pointerdown",function(ev){
    ev.stopPropagation();
    scrubbing=true;
    seek.classList.add("dragging");
    seek.setPointerCapture(ev.pointerId);
    wasPlayingBeforeScrub=!v.paused;
    if(wasPlayingBeforeScrub)v.pause();
    var dur=isFinite(v.duration)&&v.duration>0?v.duration:0;
    if(dur>0)seekTo(ratioFromEvent(seek,ev)*dur);
    updateSeekTip(ev);
    reveal();
  });
  seek.addEventListener("pointermove",function(ev){
    updateSeekTip(ev);
    if(!scrubbing)return;
    var dur=isFinite(v.duration)&&v.duration>0?v.duration:0;
    if(dur>0)seekTo(ratioFromEvent(seek,ev)*dur);
  });
  function endScrub(ev){
    if(!scrubbing)return;
    scrubbing=false;
    seek.classList.remove("dragging");
    if(ev&&seek.hasPointerCapture&&seek.hasPointerCapture(ev.pointerId))seek.releasePointerCapture(ev.pointerId);
    if(wasPlayingBeforeScrub&&!v.ended){var p=v.play();if(p&&p.catch)p.catch(function(){});}
    syncPlay();
  }
  seek.addEventListener("pointerup",endScrub);
  seek.addEventListener("pointercancel",endScrub);
  seek.addEventListener("pointerleave",function(){if(!scrubbing)seekTip.classList.remove("visible");});
  var volRail=vol.querySelector(".vol-rail");
  vol.addEventListener("pointerdown",function(ev){
    ev.stopPropagation();
    draggingVol=true;
    vol.setPointerCapture(ev.pointerId);
    setVolumeRatio(ratioFromEvent(volRail||vol,ev),false);
  });
  vol.addEventListener("pointermove",function(ev){if(draggingVol)setVolumeRatio(ratioFromEvent(volRail||vol,ev),false);});
  function endVol(ev){
    if(!draggingVol)return;
    draggingVol=false;
    if(ev&&vol.hasPointerCapture&&vol.hasPointerCapture(ev.pointerId))vol.releasePointerCapture(ev.pointerId);
    reveal();
  }
  vol.addEventListener("pointerup",endVol);
  vol.addEventListener("pointercancel",endVol);
  vol.addEventListener("keydown",function(ev){
    if(ev.key==="ArrowLeft"){ev.preventDefault();ev.stopPropagation();setVolumeRatio((v.muted?0:v.volume)-0.05,true);}
    else if(ev.key==="ArrowRight"){ev.preventDefault();ev.stopPropagation();setVolumeRatio((v.muted?0:v.volume)+0.05,true);}
  });
  btnPlay.addEventListener("click",function(ev){ev.stopPropagation();togglePlay(false);});
  centerPlay.addEventListener("click",function(ev){ev.stopPropagation();togglePlay(false);});
  btnBack.addEventListener("click",function(ev){ev.stopPropagation();skip(-10);});
  btnFwd.addEventListener("click",function(ev){ev.stopPropagation();skip(10);});
  btnMute.addEventListener("click",function(ev){ev.stopPropagation();toggleMute(false);});
  btnFs.addEventListener("click",function(ev){ev.stopPropagation();post({type:"minicode:video-fullscreen"});});
  btnSpeed.addEventListener("click",function(ev){
    ev.stopPropagation();
    var open=speedMenu.hidden;
    speedMenu.hidden=!open;
    btnSpeed.setAttribute("aria-expanded",open?"true":"false");
    reveal();
  });
  speedMenu.addEventListener("click",function(ev){
    ev.stopPropagation();
    var target=ev.target.closest(".speed-opt");
    if(!target)return;
    var rate=parseFloat(target.getAttribute("data-rate"));
    if(isFinite(rate))setRate(rate,true);
    closeSpeed();
  });
  controls.addEventListener("pointerenter",function(){hoverControls=true;reveal();});
  controls.addEventListener("pointerleave",function(){hoverControls=false;reveal();});
  controls.addEventListener("focusin",reveal);
  controls.addEventListener("focusout",reveal);
  stage.addEventListener("pointermove",reveal);
  stage.addEventListener("pointerleave",function(){if(canHide())stage.classList.add("idle");});
  stage.addEventListener("click",function(ev){
    if(controls.contains(ev.target)||centerPlay.contains(ev.target))return;
    if(!speedMenu.hidden){closeSpeed();return;}
    clearTimeout(clickTimer);
    clickTimer=setTimeout(function(){togglePlay(false);},180);
  });
  stage.addEventListener("dblclick",function(ev){
    if(controls.contains(ev.target)||centerPlay.contains(ev.target))return;
    clearTimeout(clickTimer);
    post({type:"minicode:video-fullscreen"});
  });
  document.addEventListener("keydown",function(ev){
    if(ev.metaKey||ev.ctrlKey||ev.altKey)return;
    var key=ev.key;
    if(key==="Escape"){
      ev.preventDefault();
      if(!speedMenu.hidden){closeSpeed();return;}
      if(isFullscreen){post({type:"minicode:video-fullscreen"});return;}
      v.pause();
      post({type:"minicode:video-close"});
      return;
    }
    if(key===" "||key==="k"||key==="K"){
      if(key===" "&&document.activeElement&&document.activeElement.tagName==="BUTTON")return;
      ev.preventDefault();
      togglePlay(true);
      return;
    }
    if(key==="ArrowLeft"){ev.preventDefault();skip(ev.shiftKey?-10:-5);return;}
    if(key==="ArrowRight"){ev.preventDefault();skip(ev.shiftKey?10:5);return;}
    if(key==="j"||key==="J"){ev.preventDefault();skip(-10);return;}
    if(key==="l"||key==="L"){ev.preventDefault();skip(10);return;}
    if(key==="ArrowUp"){ev.preventDefault();setVolumeRatio((v.muted?0:v.volume)+0.1,true);return;}
    if(key==="ArrowDown"){ev.preventDefault();setVolumeRatio((v.muted?0:v.volume)-0.1,true);return;}
    if(key==="m"||key==="M"){ev.preventDefault();toggleMute(true);return;}
    if(key==="f"||key==="F"){ev.preventDefault();post({type:"minicode:video-fullscreen"});return;}
    if(key==="Home"){ev.preventDefault();seekTo(0);reveal();return;}
    if(key==="End"){ev.preventDefault();if(isFinite(v.duration))seekTo(v.duration);reveal();return;}
    if(key>="0"&&key<="9"){
      ev.preventDefault();
      if(isFinite(v.duration)&&v.duration>0){seekTo(v.duration*(parseInt(key,10)/10));reveal();}
      return;
    }
    if((key===","||key===".")&&v.paused){
      ev.preventDefault();
      seekTo(v.currentTime+(key==="."?(1/30):(-1/30)));
      reveal();
      return;
    }
    if(key==="<"||key===">"){
      ev.preventDefault();
      var idx=RATES.indexOf(v.playbackRate);
      if(idx<0)idx=2;
      var next=RATES[Math.max(0,Math.min(RATES.length-1,idx+(key===">"?1:-1)))];
      setRate(next,true);
      return;
    }
  });
  function reportError(){
    var code=v.error?v.error.code:0;
    post({type:"__ERR__",code:code});
  }
  v.addEventListener("error",reportError);
  s.addEventListener("error",reportError);
  v.addEventListener("loadedmetadata",function(){
    syncTime();
    syncPlay();
    post({type:"minicode:video-meta",width:v.videoWidth||0,height:v.videoHeight||0,duration:isFinite(v.duration)?v.duration:0});
  });
  v.addEventListener("timeupdate",syncTime);
  v.addEventListener("progress",syncTime);
  v.addEventListener("durationchange",syncTime);
  v.addEventListener("play",syncPlay);
  v.addEventListener("pause",syncPlay);
  v.addEventListener("ended",syncPlay);
  v.addEventListener("volumechange",syncVolume);
  v.addEventListener("ratechange",syncSpeed);
  v.addEventListener("waiting",function(){spinner.classList.add("visible");reveal();});
  v.addEventListener("canplay",function(){spinner.classList.remove("visible");reveal();});
  v.addEventListener("playing",function(){spinner.classList.remove("visible");syncPlay();});
  document.addEventListener("visibilitychange",function(){if(document.hidden)v.pause();});
  syncPlay();
  syncTime();
  syncVolume();
  syncSpeed();
  syncFullscreen(false);
  stage.focus();
})();
"#;
