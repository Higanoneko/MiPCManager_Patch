// 隔离的设置页逻辑测试，只拼接 tests/fixtures/Settings.js。
"use strict";
const assert = require("node:assert/strict");
const applied = process.argv[2] === "true";
const Section = {Camera:"camera", MeetingAssistant:"meeting", AnomalyRepair:"repair", Touchpad:"touch"};
const Options = {}, Device = {}, Feature = {}, Box = {P52:"P52"};
const Mi = {P52:"P52",Q52:"Q52",P58:"P58",P59:"P59",M56:"M56",M57:"M57"};
let actualModel = "OtherVendor";
const info = () => ({productModel:actualModel}), model = info;
const lookup = () => ({tabs:{deviceConnect:{features:[]}}});
const has = () => false, features = () => ({hasFeature:has});
const react = {useMemo:fn=>fn(),useEffect:fn=>fn(),useState:()=>[false]};
const f = () => false, settings = () => "dark";
const enabled = false, connected = false;
const driver = "driver-state", battery = "performance-state";
const navigator = {maxTouchPoints:0}, c = {jsx:()=>true}, styles = {a:{}};
const body = {}, render = () => true;
const calls = [];
const call = name => calls.push(name);
const api = async () => ({btn_switch:true});

/*fixture*/

const subject = {tabs:{}};
assert.equal(modelTab(subject,Section.MeetingAssistant,{}),applied);
assert.equal(modelTab(subject,Section.AnomalyRepair,{}),applied);
assert.equal(modelTab(subject,Section.Touchpad,{}),applied);
for (const permission of [true,false]) {
    assert.equal(modelTab(subject,Section.Camera,{cameraPermitted:permission}),permission);
}
assert.deepEqual(renderMeeting(),[applied,applied]);
const files = renderFiles();
assert.equal(!!files,applied);
if (applied) {
    assert.equal(files.checked,false);
    assert.equal(files.disabled,true);
}
assert.equal(cleanup().moreSettingsType,applied?"cleanup":undefined);
assert.equal(extra("driver","OtherVendor",true),driver);
assert.equal(extra("battery","OtherVendor",true),battery);
assert.equal(extra("touch","P59",true),applied);
assert.equal(extra("xiaomiNetworkModule","M56",false),false);
assert.equal(extra("xiaomiNetworkModule","M56",true),applied);
assert.equal(extra("xiaomiNetworkModule","OtherVendor",true),true);
assert.deepEqual(pad().slice(0,3),[false,applied,false]);
actualModel = "P52";
assert.deepEqual(pad().slice(0,3),[true,true,true]);
assert.equal(display("P59",false),false);
assert.equal(display("P59",true),applied);
assert.equal(display("OtherVendor",false),false);
assert.equal(display("OtherVendor",true),true);
assert.equal(osd("OtherVendor"),applied);
assert.equal(osd("P58"),true);
assert.equal(touch("OtherVendor")[1],false);
assert.deepEqual(calls,[]);
navigator.maxTouchPoints = 5;
assert.equal(touch("OtherVendor")[1],applied);
navigator.maxTouchPoints = 0;
assert.equal(touch("P52")[1],true);
assert.deepEqual(calls,applied?["get_screen_touch","get_screen_touch"]:["get_screen_touch"]);
