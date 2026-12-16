// 合成的 6.0 设置页。变量名故意不同，API 只作静态字符串匹配。
function modelTab(x, tab, flags) {
    if(tab===Section.Camera)return flags.cameraPermitted;
    var z;
    return tab===Section.MeetingAssistant?!0===(null===(z=x.tabs.meetingAssistant)||void 0===z?void 0:z.enabled):tab===Section.Touchpad?!0===(null===(z=x.tabs.touchpad)||void 0===z?void 0:z.enabled):tab===Section.AnomalyRepair?[Mi.P52,Mi.N56SR,Mi.N57SR,Mi.Q52,Mi.P58,Mi.P59].includes(x):(Section.CleanupAcceleration,!1)
}
const pages=[{value:"meetingAssistant",gate:{type:"settingTab",tab:Section.MeetingAssistant}},{value:"anomalyRepair",gate:{type:"settingTab",tab:Section.AnomalyRepair}}];
function renderMeeting(){
    const {hasFeature:has}=features(),voice=has(Section.MeetingAssistant,Options.SmartNoiseCanceling),network=has(Section.MeetingAssistant,Options.BandwidthProtection);
    return [voice,network];
}
function renderFiles(){
    const f=info().productModel,h=Boolean(f&&function(x,y){var $val;return!0===(null===($val=lookup(x).tabs.deviceConnect)||void 0===$val?void 0:$val.features.includes(y))}(f,Device.RemoteFileManager)),x="unused";
    return h&&{checked:enabled,disabled:!connected,onChange:()=>call("smartshare.appSetting.setRemoteFileManagement",{enabled:!enabled})};
}
function cleanup(){
    const {productModel:p}=model(),show=[Box.P52,Box.N56SR,Box.N57SR,Box.Q52].includes(p),i=f((s=>s.cleanup.cleanupStage));
    return {moreSettingsType:show?"cleanup":void 0};
}
const names=["smartshare.appSetting.getRemoteFileManagement","voiceprint_record_info","voiceprint_record_start","get_meeting_bandwidth_protection","set_meeting_bandwidth_protection","get_application_anomaly_monitoring_and_repair","get_abnormal_restart_environment_recovery","set_application_anomaly_monitoring_and_repair","set_abnormal_restart_environment_recovery","get_insufficient_disk_space_reminder","set_insufficient_disk_space_reminder"];
const hotkey={onMouseDown:e=>{1!==e.button||f||(e.preventDefault(),P("MMouseButtonDown")),2!==e.button||d||(e.preventDefault(),P("RMouseButtonDown"))},allowThree:!0,disableRightKey:!0,disableMiddleKey:!0};
const extraPages=[{value:"touchpadSetting",gate:{type:"settingTab",tab:Section.Touchpad}},{value:"xiaomiNetworkModule",gate:{type:"xiaomiNetworkModule"}}];
function extra(type,m,network){
    const touch=Object(react.useMemo)((()=>![Mi.P58,Mi.P59].includes(m)),[m]),allowed=Object(react.useMemo)((()=>![Mi.M56,Mi.M57].includes(m)),[m]);
    switch(type){case"xiaomiNetworkModule":return allowed&&network;case"driver":return driver;case"battery":return battery;default:return touch;}
}
function pad(){
    const {productModel:p}=model(),advanced=[Mi.P52,Mi.Q52].includes(p),tap=[Mi.P52,Mi.Q52].includes(p),selector=[Mi.P52,Mi.Q52].includes(p),[a]=react.useState();
    return [advanced,tap,selector,"get_single_finger_click_enable","set_single_finger_click_enable","get_touchpad_pressing_sensitivity","set_touchpad_pressing_sensitivity"];
}
function display(m,hardware){
    const d=has(Section.Display,Feature.AiBrightness),restricted=[Mi.P58,Mi.P59,Mi.M56,Mi.M57].includes(m),text=["is_support_ai_brightness","get_aibrightness_state","set_aibrightness"];
    return !restricted&&(d||hardware);
}
function touch(m){
    Object(react.useEffect)((()=>{[Mi.P52,Mi.Q52].includes(m)&&(console.log("Touch"),call("get_screen_touch"))}),[m]);
    return [render({children:[body]}),[Mi.P52,Mi.Q52].includes(m)&&Object(c.jsx)(c.Fragment,{children:Object(c.jsx)("div",{className:styles.a["setting-card-touch"],onClick:()=>call("set_screen_touch")})})];
}
const networkFlag="xiaomi_network_module_supported";
function osd(model){
    const list=[Mi.P58],theme=settings((e=>e.theme.resolvedTheme)),show=list.includes(model);return Object(react.useEffect)((()=>{(async function(){const caps=await api("get_osd_caps_lock_enabled");return caps.btn_switch})()}),[]),show;
}
const osdNames=["get_osd_num_lock_enabled","register_osd_num_lock_enabled","set_osd_num_lock_enabled"];
