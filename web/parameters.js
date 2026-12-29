// Shared by the task window and the configuration editor. Words are argv entries,
// never shell source. Quotes only group text, with no interpolation.
const MiseForm = (() => {
  const sensitive = /token|secret|password|passwd|credential|auth|cookie|private|api[-_]?key|bearer|(?:^|[-_])(?:key|pass)(?:$|=)/i;
  function browse(input, directory = false) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = "…";
    button.title = directory ? "Choose working directory" : "Choose file";
    const box = document.createElement("span");
    box.className = "path";
    input.replaceWith(box);
    box.append(input,button);
    button.onclick = () => {
      const sessionId = "path-" + Date.now() + Math.random();
      pending = {sessionId,input};
      openidea.postMessage(JSON.stringify({op:"pickPath",sessionId,directory}));
    };
  }
  let pending;
  globalThis.openidea?.onMessage(raw => {
    if (!pending) return;
    const msg = JSON.parse(raw);
    if (msg.sessionId !== pending.sessionId || msg.op !== "pickedPath") return;
    const {input} = pending;
    pending = null;
    if (!input.isConnected) return;
    if (msg.error) {
      input.title = msg.error;
      input.placeholder = "Enter path manually";
    } else if (msg.path) {
      input.value = msg.path;
      input.dispatchEvent(new Event("input"));
    }
  });
  function words(text) {
    let token = "", quote = "", started = false;
    const result = [];
    for (let i = 0; i < text.length; i++) {
      const ch = text[i];
      if (!quote && /\s/.test(ch)) {
        if (started) result.push(token);
        token = ""; started = false;
        continue;
      }
      started = true;
      if (ch === quote) quote = "";
      else if (!quote && (ch === '"' || ch === "'")) quote = ch;
      else if (ch === "\\" && quote !== "'" && /["'\\]/.test(text[i+1] || "")) token += text[++i];
      else token += ch;
    }
    if (quote) throw Error("Close the quotation mark in the arguments.");
    if (started) result.push(token);
    return result;
  }
  const format = args => args.map(s => /^[\w./:@=,+-]+$/.test(s) ? s : JSON.stringify(s)).join(" ");
  function preview(env, cwd, opts, task, args) {
    const prefix = ["mise", ...(env ? ["-E",env] : []), ...(cwd ? ["-C",cwd] : []), "run", ...opts, task];
    return format([...prefix, ...args.map((v,i) =>
      sensitive.test(v) || (i && sensitive.test(args[i-1])) || /:\/\/[^/]*@/.test(v) ? "••••" : v)]);
  }

  function profiles(select, custom, names, value, inherited) {
    select.replaceChildren();
    if (inherited !== undefined) select.add(new Option("Project default" + (inherited ? " (" + inherited + ")" : ""), "@"));
    select.add(new Option("No explicit environment", ""));
    for (const name of new Set([...names, ...(value && value !== "@" ? [value] : [])])) {
      select.add(new Option(name,name));
    }
    select.add(new Option("Custom…","?"));
    select.value = value;
    custom.hidden = true;
  }
  function selected(select, custom) {
    custom.hidden = select.value !== "?";
    if (select.value !== "?") return select.value;
    const env = custom.value.trim();
    if (!/^[a-z0-9_][a-z0-9_.-]*(,[a-z0-9_][a-z0-9_.-]*)*$/i.test(env) || env.includes("..") || env.length > 128)
      throw Error("Enter an environment name or a comma-separated list.");
    return env;
  }

  // Unknown or noncanonical saved argv stays in manual mode without reordering.
  function parameters(host, fields, saved, changed) {
    host.replaceChildren();
    const controls = [];
    let pos = 0;
    for (const f of fields) {
      let value = "";
      if (f.option && saved[pos] === f.option) {
        pos++;
        value = f.boolean ? true : saved[pos++];
      } else if (!f.option && pos < saved.length && !saved[pos].startsWith("-")) {
        value = saved[pos++];
      }
      const row = document.createElement("label");
      const title = document.createElement("span");
      title.textContent = (f.option || f.name) + (f.required ? " *" : "");
      const input = document.createElement(f.choices.length ? "select" : "input");
      if (f.choices.length) {
        input.add(new Option(f.hasDefault ? "Mise default" : "Select…",""));
        for (const choice of f.choices) input.add(new Option(choice, choice));
      } else {
        input.type = f.boolean ? "checkbox" : "text";
        input.placeholder = f.hasDefault ? "Mise default" : f.help || f.name;
        input.autocomplete = "off";
      }
      if (f.boolean) input.checked = !!value;
      else input.value = value ?? "";
      input.title = row.title = f.help;
      input.addEventListener("input",changed);
      row.append(title,input);
      if (!f.boolean && !f.choices.length && /(file|path|dir|directory)$/i.test(f.name))
        browse(input, /dir(ectory)?$/i.test(f.name));
      controls.push([f,input]);
      host.append(row);
    }
    const read = (check = true) => {
      const args = [];
      let gap = false;
      for (const [f,input] of controls) {
        const value = f.boolean ? input.checked : input.value;
        if (!value) {
          if (check && f.required) throw Error("Required argument: " + f.name);
          if (!f.option) gap = true;
          continue;
        }
        if (f.option) args.push(f.option);
        else if (gap && check) throw Error("Fill the preceding argument first.");
        if (!f.boolean) args.push(value);
      }
      return args;
    };
    if (JSON.stringify(saved) !== JSON.stringify(read(false))) {
      host.replaceChildren();
      return null;
    }
    return read;
  }
  function validate(args, persist) {
    if (args.includes(":::") || args.length > 254 || args.some(s => /[\0\r\n]/.test(s) || s.length>32768))
      throw Error("Enter a single task with single-line arguments.");
    if (persist && args.some(s => sensitive.test(s) || /:\/\/[^/]*@/.test(s)))
      throw Error("Use Mise environment variables for secrets. Configuration arguments are saved as plain text.");
    return args;
  }
  return {browse,words,format,preview,profiles,selected,parameters,validate};
})();

// WebKit's native popup ignores the IDE palette. Keep the select as the form
// control and render its open list inside the themed plugin frame.
if (typeof document !== "undefined" && document.addEventListener) {
  let popup;
  function openOptions(select) {
    if (!select.options.length) return;
    const menu = document.createElement("div");
    menu.className = "mise-options";
    menu.id = "mise-options";
    menu.setAttribute("role","listbox");
    let active = Math.max(0,select.selectedIndex);
    function highlight(index) {
      const row = menu.children[index];
      if (!row) return;
      menu.children[active]?.classList.remove("active");
      active = index;
      row.classList.add("active");
      select.setAttribute("aria-activedescendant",row.id);
      row.scrollIntoView({block:"nearest"});
    }
    function close() {
      observer.disconnect();
      menu.remove();
      select.removeAttribute("aria-activedescendant");
      select.removeAttribute("aria-controls");
      select.setAttribute("aria-expanded","false");
      select.removeEventListener("blur",close);
      popup = null;
    }
    function choose(index) {
      close();
      if (select.selectedIndex === index) return;
      select.selectedIndex = index;
      select.dispatchEvent(new Event("input",{bubbles:true}));
      select.dispatchEvent(new Event("change",{bubbles:true}));
    }
    for (const option of select.options) {
      const row = document.createElement("div"), index = option.index;
      row.id = menu.id + "-" + index;
      row.setAttribute("role","option");
      row.setAttribute("aria-selected",String(option.selected));
      row.textContent = option.text;
      row.onmousemove = () => highlight(index);
      row.onclick = () => choose(index);
      menu.append(row);
    }
    menu.onmousedown = e => e.preventDefault();
    const observer = new MutationObserver(close);
    observer.observe(select,{childList:true});
    select.focus();
    select.setAttribute("aria-controls",menu.id);
    select.setAttribute("aria-expanded","true");
    select.addEventListener("blur",close);
    const box = select.getBoundingClientRect();
    const below = innerHeight - box.bottom, above = box.top;
    const up = below < Math.min(180,menu.childElementCount * 28 + 8) && above > below;
    Object.assign(menu.style,{left:box.left+"px",minWidth:box.width+"px",
      width:"max-content",maxWidth:Math.min(innerWidth-8,Math.max(box.width,360))+"px",
      maxHeight:Math.min(280,(up ? above : below)-5)+"px",
      [up ? "bottom" : "top"]:(up ? innerHeight-box.top+2 : box.bottom+2)+"px"});
    (select.closest("dialog") || document.body).append(menu);
    if (box.left + menu.offsetWidth > innerWidth) menu.style.left = Math.max(4,box.right-menu.offsetWidth)+"px";
    popup = {select,menu,close,key(key) {
      if (key === "Enter" || key === " ") choose(active);
      else if (key === "Escape") close();
      else if (key === "ArrowDown") highlight(active+1);
      else if (key === "ArrowUp") highlight(active-1);
      else if (key === "Home") highlight(0);
      else if (key === "End") highlight(menu.childElementCount-1);
      else return false;
      return true;
    }};
    highlight(active);
  }
  document.addEventListener("mousedown",e => {
    if (popup?.menu.contains(e.target)) return;
    const same = popup?.select === e.target;
    popup?.close();
    if (e.button !== 0 || !e.target.matches("select:enabled")) return;
    e.preventDefault();
    if (!same) openOptions(e.target);
  },true);
  document.addEventListener("keydown",e => {
    if (popup && popup.key(e.key)) {
      e.preventDefault();
      e.stopPropagation();
    } else if (!popup && e.target.matches("select:enabled") &&
        (["Enter"," ","F4"].includes(e.key) || (e.altKey && e.key==="ArrowDown"))) {
      e.preventDefault();
      openOptions(e.target);
    } else if (popup && e.key !== "Shift") popup.close();
  },true);
}
