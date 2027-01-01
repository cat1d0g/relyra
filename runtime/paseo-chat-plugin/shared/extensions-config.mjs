// Client-side validation is for owner feedback only. Runtime validates DNS/IP,
// the pinned endpoint, path restrictions and actual process privileges.
export function isPublicHttps(value){
 if(typeof value!=='string'||value.length>2048||!/^[^\x00-\x20\x7f\\]+$/.test(value)||!value.startsWith('https://')||/[?#]/.test(value))return false;
 try{
  const u=new URL(value);const host=u.hostname.toLowerCase().replace(/\.$/,'');
  if(u.protocol!=='https:'||!host||u.username||u.password||u.port&&u.port!=='443'||host==='localhost'||host==='localhost.localdomain'||host.endsWith('.localhost')||host.endsWith('.local'))return false;
  if(/^\d+\.\d+\.\d+\.\d+$/.test(host)){
   const [a,b]=host.split('.').map(Number);
   if(a===0||a===10||a===127||a===169&&b===254||a===172&&b>=16&&b<=31||a===192&&b===168||a===100&&b>=64&&b<=127||a>=224)return false;
  }
  if(/^\[(?:::|::1\]|::ffff:|f[cd]|fe[89ab])/i.test(host))return false;
  return true;
 }catch{return false;}
}

// A path copied by the owner from the Mac Finder, never a URL or VM path.
// This only checks syntax; the private host importer verifies the actual tree,
// ownership, symlinks, archive safety and all file/size limits.
export function isSkillImportPath(value){
 return typeof value==='string'&&value.length<=2048&&/^\/[^\x00-\x1f\x7f]+$/.test(value)&&new TextEncoder().encode(value).length<=2048&&value.split('/').slice(1).every((part,index,parts)=>part!=='.'&&part!=='..'&&(part!==''||index===parts.length-1));
}
export function isSkillMainPath(value){
 return typeof value==='string'&&value.length<=1024&&/\.md$/i.test(value)&&!/[\x00-\x1f\x7f\\]/.test(value)&&value.split('/').every(part=>part!==''&&part!=='.'&&part!=='..');
}
