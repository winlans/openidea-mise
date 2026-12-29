// Run with node --test scripts/test_forms.cjs
const test = require("node:test");
const assert = require("node:assert/strict");
const fs = require("node:fs");
const source = fs.readFileSync(__dirname + "/../web/parameters.js", "utf8");
const form = new Function(source + "\nreturn MiseForm;")();

test("argv retains spaces, quotes, empty values and literal shell syntax", () => {
  const args = ["", "two words", "a'b", 'a"b', "中文", "C:\\bin\\test", "$(echo x)"];
  assert.deepEqual(form.words(form.format(args)),args);
  assert.deepEqual(form.words("--port 8080 'hello there'"),["--port","8080","hello there"]);
  assert.throws(() => form.words("'unclosed"));
  assert.throws(() => form.validate([":::"],true));
});

test("preview and persisted controls do not expose recognized credentials", () => {
  const args=["--token","private-value","--password=sample"];
  assert.doesNotMatch(form.preview("test","",[],"dev",args),/private-value|sample/);
  assert.throws(() => form.validate(args,true));
  assert.equal(form.preview("dev","backend",["--force"],"build",["v1 beta"]),
    'mise -E dev -C backend run --force build "v1 beta"');
});

test("usage fields preserve saved argv and require missing arguments", () => {
  const host = {children:[],replaceChildren(){this.children=[]},append(row){this.children.push(row)}};
  global.document = {createElement(){return {add(){},addEventListener(){},append(_,i){this.input=i}}}};
  global.Option = class {};
  const fields = [
    {name:"stage",required:true,choices:["dev","test"],option:""},
    {name:"version",choices:[],option:"--version",hasDefault:true},
    {name:"dry",choices:[],option:"--dry-run",boolean:true}
  ];
  const read=form.parameters(host,fields,[],()=>{});
  assert.throws(()=>read(), /Required/);
  host.children[0].input.value="test";
  host.children[2].input.checked=true;
  assert.deepEqual(read(),["test","--dry-run"]);
  const saved=["dev","--version","v1 beta","--dry-run"];
  assert.deepEqual(form.parameters(host,fields,saved,()=>{})(),saved);
  assert.equal(form.parameters(host,fields,["--extra"],()=>{}),null);
});

test("configuration keeps saved flags and separates the Mise preview from IDE overrides", async () => {
  const controls = {};
  const element = () => ({
    value:"", children:[], append(...items){this.children.push(...items)},
    replaceChildren(...items){this.children=items}, replaceWith(){}, add(){},
    addEventListener(event,fn){this[event]=fn}
  });
  const document = {createElement:element, querySelector:element, getElementById:id => controls[id] ??= element()};
  const config = {id:"task",kind:"plugin",params:{miseOptions:'["--force","--skip-deps"]'},
    args:["run","dev","--port","8080"],projectRoot:"/p",cwd:"/p"};
  let receive, request, patch, lookup;
  const openidea = {
    runConfig:{get:async()=>config,onChange(){},setErrors(){},patch:async p=>{patch=p}},
    onMessage:fn=>{receive=fn},postMessage:text=>{request=JSON.parse(text)}
  };
  const editor = fs.readFileSync(__dirname + "/../web/run-config.js","utf8");
  new Function("window","document","ResizeObserver","Option","setTimeout",source + "\n" + editor)(
    {openidea},document,class {observe(){}},class {},fn=>{lookup=fn});
  await Promise.resolve();
  lookup();
  assert.equal(controls.options.value,"--force --skip-deps");
  assert.equal(controls.raw.value,"--port 8080");
  receive(JSON.stringify({...request,defaultProfile:"test",profiles:["test"],tasks:["dev"],
    fields:[],environment:[{name:"STAGE",value:"preview-only"}]}));
  assert.equal(controls.variables.children[0].children[1].textContent,"preview-only");
  controls.options.input();
  assert.equal(patch.params.miseOptions,config.params.miseOptions);
  assert.deepEqual(patch.args,config.args);
  assert.ok(!("env" in patch));
  assert.doesNotMatch(JSON.stringify(patch),/preview-only/);
});
