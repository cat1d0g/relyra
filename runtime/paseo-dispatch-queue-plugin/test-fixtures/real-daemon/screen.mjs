// Exercise the packaged client entry and its handlers through a real DaemonClient.
// Only the native view primitives and hook scheduler are simulated, no desktop UI.
import assert from 'node:assert/strict';
import {setImmediate as tick} from 'node:timers/promises';
export async function screen({load,root,client}){
 const {compileDirectoryPlugin}=await load('@getpaseo/server/dist/server/server/plugins/compiler-build.js');
 const {clientBundle,manifest}=await compileDirectoryPlugin(root+'/plugin','0.22.4');
 const rpc=await load('@getpaseo/plugin/dist/rpc.js');
 const zod=await load('zod/index.js');
 const state=[];let cursor=0,registered,pending,last;
 const hooks={useState(value){const i=cursor++;if(!(i in state))state[i]=value;return [state[i],v=>state[i]=v];},
  useRef(value){const i=cursor++;return state[i]??={current:value};},useEffect(f){f();}};
 const jsx=(type,props)=>({type,props});
 const modules={'react':hooks,'react/jsx-runtime':{jsx,jsxs:jsx},'react-native':Object.fromEntries(['ScrollView','View','Text','Pressable','ActivityIndicator'].map(k=>[k,k])),
  '@getpaseo/plugin/client/ui':{TextInput:'TextInput'},'@getpaseo/plugin/client':{},'@getpaseo/plugin':rpc,zod};
 const plugin=Function('return '+clientBundle)( )(name=>{assert(Object.hasOwn(modules,name),name);return modules[name];});
 const setup=plugin.default??plugin;
 const remove=setup({addScreen(s){registered=s;return ()=>{};},addWorkspacePanel(){return ()=>{};},addSidebarHeaderItem(){return ()=>{};},
  rpc(contract,input){assert(!pending);pending=rpc.callPluginRpc(contract,(method,data)=>client.invokePluginRpc(manifest.id,method,data),input).then(v=>last=v);return pending;}});
 assert.equal(registered.id,'dispatch-handoff');
 function render(){
  cursor=0;const items=[];
  function walk(n){
   if(Array.isArray(n))return n.map(walk).join('');
   if(n==null||typeof n==='boolean')return '';
   if(typeof n!=='object')return String(n);
   if(typeof n.type==='function')return walk(n.type(n.props));
   const words=walk(n.props.children);items.push({...n,words});return words;
  }
  const words=walk(registered.Component({theme:{colors:{}},layout:{compact:false}}));
  return {items,words};
 }
 function enter(label,value){
  const n=render().items.find(n=>n.type==='TextInput'&&n.props.placeholder===label);
  assert(n&&n.props.editable!==false,label);n.props.onChangeText(value);
 }
 async function click(label,index=0){
  const v=render(),n=v.items.filter(n=>n.type==='Pressable'&&n.words===label)[index];
  assert(n&&!n.props.disabled,label+' '+v.words.slice(-220));last=null;n.props.onPress();
  await pending;await tick();pending=null;return last;
 }
 return {enter,click,remove,words:()=>render().words};
}
