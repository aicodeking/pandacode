(() => {
      const a = __PANDACODE_ARGS__;
      const check = deadline => {
        if (a.expectedUrl && globalThis.location.href !== a.expectedUrl) throw new Error(a.urlError);
        if (a.expectedNonce && document.__pandacodeDocumentNonce !== a.expectedNonce) throw new Error(a.documentError);
        if (a.requestId && !document.__pandacodeBeforeDeadline?.(Math.min(a.deadlineMs, deadline))) throw new Error(a.requestError);
      };
      const run = deadline => {
      try {
        check(deadline);
        if (a.action === 'document') {
          return JSON.stringify({url: location.href, documentNonce: document.__pandacodeDocumentNonce});
        }
        if (a.action === 'read') {
          const visible = el => el.getClientRects().length && getComputedStyle(el).visibility !== 'hidden';
          const selector = el => {
            if (el.id) return '#' + CSS.escape(el.id);
            const parts=[];
            while(el && el !== document.body && parts.length < 64) {
              const tag=el.localName, siblings=el.parentElement ? [...el.parentElement.children].filter(n=>n.localName===tag) : [];
              parts.unshift(tag + (siblings.length>1 ? ':nth-of-type('+(siblings.indexOf(el)+1)+')' : '')); el=el.parentElement;
            }
            return el === document.body ? 'body > ' + parts.join(' > ') : '';
          };
          check(deadline);
          const elements=[...document.querySelectorAll('a,button,input,textarea,select,[role=button]')].filter(visible).slice(0,100)
            .map(el=>({selector:selector(el),tag:el.localName,label:(el.getAttribute('aria-label')||el.textContent||el.getAttribute('placeholder')||'').slice(0,180),type:el.getAttribute('type'),disabled:!!el.disabled})).filter(el=>el.selector && el.selector.length<=2048);
          return JSON.stringify({url:location.href,documentNonce:document.__pandacodeDocumentNonce,title:document.title,text:(document.body?.innerText||'').slice(0,24000),elements});
        }
        const el=document.querySelector(a.selector);
        if(!el || !el.getClientRects().length || getComputedStyle(el).visibility === 'hidden' || el.disabled) throw new Error('Element is unavailable or disabled. Read the page again.');
        if(a.action==='click') {check(deadline); el.click(); return JSON.stringify({clicked:true});}
        if (!(el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) || (el instanceof HTMLInputElement && ['file','hidden','submit','button','checkbox','radio','image','reset'].includes(el.type))) throw new Error('Select a text input or textarea.');
        if(el.readOnly) throw new Error('Input is read only.');
        const setter=Object.getOwnPropertyDescriptor(el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype,'value').set;
        check(deadline);
        setter.call(el,a.text); el.dispatchEvent(new Event('input',{bubbles:true})); el.dispatchEvent(new Event('change',{bubbles:true}));
        return JSON.stringify({typed:true});
      } catch(error) {return JSON.stringify({error:String(error.message||error).slice(0,500)});}
      };
      if (!a.requestId) return run();
      try {
        check(a.deadlineMs);
        const { invoke } = globalThis.__TAURI_INTERNALS__;
        const claim = {requestId:a.requestId, revocationToken:a.revocationToken, documentNonce:document.__pandacodeDocumentNonce};
        // Redemption happens when this script actually runs, after any native
        // renderer queue delay. A revoked or expired ticket cannot reach the DOM.
        void invoke('browser_dispatch_exchange', claim).then(deadline =>
          invoke('browser_dispatch_exchange', {...claim, result:run(deadline)})
        ).catch(() => {});
        return '{}';
      } catch(error) {return JSON.stringify({error:String(error.message||error).slice(0,500)});}
    })()
