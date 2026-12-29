(() => {
  const bridge = window.openidea, api = bridge.runConfig, form = MiseForm;
  const $ = id => document.getElementById(id);
  form.browse($("cwd"),true);
  const sessionId = "config-" + Date.now() + Math.random();
  let catalogLoaded = false, config, timer, requestId = 0, inherited = "", readFields = null;
  const profile = () => form.selected($("env"),$("custom"));
  const task = () => $("task").value.trim();
  function error(message) {
    $("copy").hidden = !!message;
    $("error").textContent = message;
    api.setErrors(message ? {task:message.slice(0,500)} : {});
  }
  function update(save = true) {
    try {
      const name = task(), env = profile(), cwd = $("cwd").value.trim();
      if ((!name && !config.template) || /^-|^:::$/.test(name) || name.length > 256)
        throw Error("Enter a Mise task name.");
      if (cwd.split(/[\\/]/).includes("..")) throw Error("Use a directory inside the project.");
      const opts = form.words($("options").value);
      if (opts.some(v => (v.startsWith("--jobs=") && Number(v.slice(7))>65535) || !/^--(force|skip-deps|skip-tools|continue-on-error|verbose|quiet|raw|locked|jobs=[1-9]\d{0,4}|output=(prefix|interleave|keep-order|quiet))$/.test(v)))
        throw Error("Unsupported Mise option. See the field tooltip for supported flags.");
      const args = form.validate(readFields ? readFields() : form.words($("raw").value),true);
      if (args.length + opts.length > 250) throw Error("Too many arguments.");
      const effective = env === "@" ? inherited : env;
      $("preview").textContent = form.preview(effective, cwd === config.projectRoot ? "" : cwd, opts, name, args);
      error("");
      if (save) {
        const patch = {
          args:name ? ["run",name,...args] : ["run"], cwd:cwd || null,
          params:{
            miseProfile:env === "@" ? null : env || "@none",
            miseOptions:opts.length ? JSON.stringify(opts) : null,
            miseDebugger:$("debugger").value === "auto" ? null : $("debugger").value
          }
        };
        lastPatch = signature({...config,...patch,params:{
          miseProfile:patch.params.miseProfile ?? undefined, miseOptions:patch.params.miseOptions ?? undefined,
          miseDebugger:patch.params.miseDebugger ?? undefined
        }});
        api.patch(patch).catch(e => error(String(e)));
      }
    } catch(e) {
      $("preview").textContent = "";
      error(e.message);
    }
  }
  function mode() {
    $("fields").hidden = !readFields;
    $("rawLabel").hidden = !!readFields;
  }
  function environment(entries, status) {
    $("env-summary").textContent = "Mise environment variables" +
      (entries ? " (" + entries.length + ")" : " · " + status);
    $("variables").replaceChildren(...(entries || []).map(({name,value}) => {
      const row = document.createElement("div");
      const key = document.createElement("span"), text = document.createElement("code");
      key.textContent = name;
      text.textContent = value;
      row.append(key,text);
      return row;
    }));
  }
  function lookup(catalog, delay = 0) {
    clearTimeout(timer);
    if (catalog) { catalogLoaded=false; environment(null,"Loading…"); }
    const id = ++requestId;
    if (readFields) $("raw").value = form.format(readFields(false));
    readFields = null;
    mode();
    timer = setTimeout(() => {
      let env;
      try { env = profile(); } catch {return}
      bridge.postMessage(JSON.stringify({op:"taskForm",sessionId,requestId:id,catalog,
        cwd:$("cwd").value.trim(),profile:env==="@" ? null : env,task:task()}));
    },delay);
  }
  // OpenIDEA echoes a detected -> saved transition after the first edit.
  // Keep the current controls (and their caret) when our fields are unchanged.
  const signature = c => JSON.stringify([c.id,c.kind,c.cwd,c.args,c.params.miseProfile,
    c.params.miseOptions,c.params.miseDebugger,c.projectRoot,c.template]);
  let lastPatch;
  function show(next) {
    if (lastPatch === signature(next)) { config = next; return; }
    lastPatch = undefined;
    config = next;
    $("task").readOnly = next.kind === "plugin";
    $("task").value = next.args[1] || "";
    $("cwd").value = next.cwd || "";
    $("raw").value = form.format(next.args.slice(2));
    const env = next.params.miseProfile ?? "@";
    form.profiles($("env"),$("custom"),[],env === "@none" ? "" : env,inherited);
    $("debugger").value = next.params.miseDebugger || "auto";
    let opts;
    try {
      opts = JSON.parse(next.params.miseOptions || "[]");
      if (!Array.isArray(opts) || !opts.every(v => typeof v === "string")) throw Error();
    } catch {error("Invalid saved Mise options."); return;}
    $("options").value = form.format(opts);
    readFields = null;
    update(false);
    lookup(true);
  }
  bridge.onMessage(raw => {
    const msg = JSON.parse(raw);
    if (msg.sessionId !== sessionId || msg.requestId !== requestId) return;
    $("hint").textContent = msg.error || msg.warning || "";
    if (msg.tasks || msg.error) environment(msg.environment,"Unavailable");
    if (msg.error) {error(msg.error); return;}
    inherited = msg.defaultProfile;
    if (msg.tasks) {
      catalogLoaded=true;
      $("tasks").replaceChildren(...msg.tasks.map(name => new Option(name,name)));
      if ($("env").value !== "?") form.profiles($("env"),$("custom"),msg.profiles,$("env").value,inherited);
    }
    if (msg.fields?.length) {
      try {readFields = form.parameters($("fields"),msg.fields,form.words($("raw").value),() => update())}
      catch {readFields = null}
      if (!readFields) $("hint").textContent = "Preserving existing arguments in manual mode.";
    }
    mode();
    update(false);
  });
  for (const id of ["task","env","custom","cwd","options","raw","debugger"]) {
    $(id).addEventListener("input", () => {
      if (["env","custom","task","cwd"].includes(id)) {
        if (id==="task") readFields=null;
        lookup(id!=="task" || !catalogLoaded,250);
      }
      update();
    });
  }
  new ResizeObserver(() => api.setHeight(document.querySelector("main").offsetHeight + 24)).observe(document.querySelector("main"));
  $("copy").onclick = () => {
    const range = document.createRange();
    range.selectNodeContents($("preview"));
    const selection = window.getSelection();
    selection.removeAllRanges();
    selection.addRange(range);
    $("copy").textContent = document.execCommand("copy") ? "Copied" : "Press Ctrl/Cmd+C";
    setTimeout(() => $("copy").textContent = "Copy", 2200);
  };
  api.onChange(show);
  api.get().then(show).catch(e => error(String(e)));
})();
