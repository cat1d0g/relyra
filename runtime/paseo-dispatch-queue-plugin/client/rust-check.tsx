import React,{useState} from 'react';
import {Pressable,ScrollView,Text,View} from 'react-native';
import {TextInput} from '@getpaseo/plugin/client/ui';
import {useWorkspace,type PluginWorkspacePanelProps} from '@getpaseo/plugin/client';
import {checkProposal,checkReceipt} from '../shared/check-request.mjs';

export function RustCheck({workspaceId,theme,layout}:PluginWorkspacePanelProps){
 const dir=useWorkspace(workspaceId,w=>w.workspaceDirectory);
 const [key,setKey]=useState(''),[entry,setEntry]=useState('src/lib.rs'),[kind,setKind]=useState('lib'),[files,setFiles]=useState('src/lib.rs');
 const [receipt,setReceipt]=useState('');
 const proposal=checkProposal({version:1,type:'rust-check-proposal',project:key.trim(),root:dir,workspace:workspaceId,entry:entry.trim(),kind,files:files.split(/\r?\n/).map(x=>x.trim()).filter(Boolean)});
 const outcome=checkReceipt(receipt,proposal);
 const muted={color:theme.colors.foregroundMuted,fontSize:13},strong={color:theme.colors.foreground,fontSize:16,fontWeight:'600' as const};
 return <ScrollView style={{flex:1,backgroundColor:theme.colors.surface0}} contentContainerStyle={{padding:layout.compact?12:20,gap:12}}>
  <Text style={strong}>Rust Check · запрос владельцу Runtime</Text>
  <Text selectable style={muted}>{dir||'Точный путь workspace недоступен.'}</Text>
  <Text style={muted}>Заполни список исходников текущего workspace. Передай JSON в панель проекта Runtime с тем же путём и ключом. Эта вкладка ничего не запускает и не имеет полномочий владельца.</Text>
  <TextInput value={key} onChangeText={setKey} placeholder="Ключ проекта из панели Runtime"/>
  <TextInput value={entry} onChangeText={setEntry} placeholder="Корневой файл src/lib.rs"/>
  <View style={{flexDirection:'row',gap:6}}>{['lib','bin'].map(k=><Pressable key={k} accessibilityRole="button" onPress={()=>setKind(k)} style={{padding:10,borderWidth:1,borderColor:theme.colors.border,backgroundColor:theme.colors.surface1,opacity:kind===k?1:0.6}}><Text style={strong}>{k}</Text></Pressable>)}</View>
  <TextInput multiline value={files} onChangeText={setFiles} placeholder="Разрешённые .rs в src/ — по одному на строку"/>
  <Text style={strong}>Запрос (скопировать целиком)</Text>
  {proposal?<Text selectable style={muted}>{JSON.stringify(proposal)}</Text>:<Text style={muted}>Нужны совпадающий зарегистрированный каталог, ключ и корректный список до 32 файлов.</Text>}
  <Text style={strong}>Полученная от владельца квитанция (не полномочие)</Text>
  <TextInput multiline value={receipt} onChangeText={setReceipt} placeholder="Вставь JSON из результата Runtime"/>
  {!!receipt&&<Text style={strong}>{outcome?(outcome.passed?'По переданной квитанции проверка пройдена.':'По переданной квитанции проверка не пройдена.'):'Квитанция не совпадает с текущим запросом.'}</Text>}
  {!!outcome&&<Text selectable style={muted}>SHA-256 исходников: {outcome.source_sha256}{'\n'}SHA-256 toolchain: {outcome.toolchain_sha256}{'\n'}{outcome.files.map(f=>f.path+' · '+f.sha256).join('\n')}{'\n'}Ручной перенос: квитанция не является доказательством подлинности.</Text>}
 </ScrollView>;
}
