const { app, BrowserWindow, ipcMain, Menu, nativeImage } = require('electron');
const { spawn, execSync } = require('child_process');
const net = require('net');
const path = require('path');
const fs = require('fs');

app.setName('Omni Mirror');

app.commandLine.appendSwitch('enable-features', 'VaapiVideoDecoder,CanvasOopRasterization');
app.commandLine.appendSwitch('disable-renderer-backgrounding');

const SCRCPY_SERVER_VERSION = '5.0.1';
const SCRCPY_PORT = 27183;
const SCRCPY_AUDIO_PORT = 28200;

// scrcpy 5.0.1 binary control message types
const SC_CONTROL_MSG_TYPE_INJECT_KEYCODE = 0;
const SC_CONTROL_MSG_TYPE_INJECT_TEXT = 1;
const SC_CONTROL_MSG_TYPE_INJECT_TOUCH_EVENT = 2;
const SC_CONTROL_MSG_TYPE_INJECT_SCROLL_EVENT = 3;
const SC_CONTROL_MSG_TYPE_BACK_OR_SCREEN_ON = 4;
const SC_CONTROL_MSG_TYPE_EXPAND_NOTIFICATION_PANEL = 5;
const SC_CONTROL_MSG_TYPE_COLLAPSE_PANELS = 7;
const SC_CONTROL_MSG_TYPE_SET_CLIPBOARD = 9;
const SC_CONTROL_MSG_TYPE_SET_DISPLAY_POWER = 10;
const SC_CONTROL_MSG_TYPE_ROTATE_DEVICE = 11;

// Android MotionEvent actions & button constants
const AMOTION_EVENT_ACTION_DOWN = 0;
const AMOTION_EVENT_ACTION_UP = 1;
const AMOTION_EVENT_ACTION_MOVE = 2;
const AMOTION_EVENT_ACTION_POINTER_DOWN = 5;
const AMOTION_EVENT_ACTION_POINTER_UP = 6;
const AMOTION_EVENT_BUTTON_PRIMARY = 1;

let mainWindow = null;
let scrcpyServerProcess = null;
let scrcpyTcpServer = null;
let videoSocket = null;
let controlSocket = null;
let activeReverseSocket = null;

// Dedicated on-demand audio server state
let audioServerProcess = null;
let audioTcpServer = null;
let audioSocket = null;
let activeAudioReverseSocket = null;

let recordingProcess = null;
let activeDeviceId = null;
let cachedDeviceSize = { width: 1080, height: 2400 };
let currentVideoSize = { width: 720, height: 1600 };
let currentStreamQuality = 'medium';
let isNotificationsExpanded = false;
let isPhoneScreenOff = false;

function getIconPath() {
  return path.join(__dirname, 'build', 'icon.png');
}

function createWindow() {
  const iconPath = getIconPath();

  mainWindow = new BrowserWindow({
    width: 1100,
    height: 780,
    title: 'Omni Mirror',
    icon: fs.existsSync(iconPath) ? iconPath : undefined,
    titleBarStyle: 'hiddenInset',
    webPreferences: {
      nodeIntegration: true,
      contextIsolation: false,
      backgroundThrottling: false
    }
  });

  mainWindow.loadFile('index.html');

  mainWindow.webContents.on('console-message', (event, level, message) => {
    if (message.includes('[OmniMirror')) {
      console.log(message);
    }
  });
}

function createMacMenu() {
  if (process.platform !== 'darwin') return;

  const template = [
    {
      label: 'Omni Mirror',
      submenu: [
        { role: 'about', label: 'About Omni Mirror' },
        { type: 'separator' },
        { role: 'hide', label: 'Hide Omni Mirror' },
        { role: 'hideOthers' },
        { role: 'unhide' },
        { type: 'separator' },
        { role: 'quit', label: 'Quit Omni Mirror' }
      ]
    },
    {
      label: 'Edit',
      submenu: [
        { role: 'undo' },
        { role: 'redo' },
        { type: 'separator' },
        { role: 'cut' },
        { role: 'copy' },
        { role: 'paste' },
        { role: 'selectAll' }
      ]
    },
    {
      label: 'View',
      submenu: [
        { role: 'reload' },
        { role: 'forceReload' },
        { role: 'toggleDevTools' }
      ]
    },
    {
      label: 'Window',
      submenu: [
        { role: 'minimize' },
        { role: 'zoom' },
        { role: 'close' }
      ]
    }
  ];

  const menu = Menu.buildFromTemplate(template);
  Menu.setApplicationMenu(menu);
}

app.whenReady().then(() => {
  const iconPath = getIconPath();
  if (process.platform === 'darwin' && fs.existsSync(iconPath)) {
    const image = nativeImage.createFromPath(iconPath);
    app.dock.setIcon(image);
  }

  createMacMenu();
  createWindow();

  app.on('activate', () => {
    if (BrowserWindow.getAllWindows().length === 0) createWindow();
  });
});

app.on('window-all-closed', () => {
  stopAudioSession();
  stopScrcpySession();
  if (process.platform !== 'darwin') app.quit();
});

function getAdbExecutable() {
  const isDev = !app.isPackaged;
  const bundledPath = isDev
    ? path.join(__dirname, 'bin', 'adb')
    : path.join(process.resourcesPath, 'bin', 'adb');

  return fs.existsSync(bundledPath) ? bundledPath : 'adb';
}

function getScrcpyServerPath() {
  const baseDir = app.isPackaged ? process.resourcesPath : __dirname;
  const jarPath = path.join(baseDir, 'bin', 'scrcpy-server.jar');
  if (fs.existsSync(jarPath)) return jarPath;
  return path.join(baseDir, 'bin', 'scrcpy-server');
}

function getDeviceDisplayName(adb, deviceId) {
  try {
    const raw = execSync(
      `"${adb}" -s ${deviceId} shell "getprop ro.product.manufacturer; getprop ro.product.marketname; getprop ro.product.model"`
    ).toString();
    const lines = raw.split(/\r?\n/).map(s => s.trim());
    const manufacturer = lines[0] || '';
    const marketName = lines[1] || '';
    const model = lines[2] || '';

    const chosenModel = marketName || model;
    if (!chosenModel) return deviceId;

    const cleanBrand = manufacturer
      ? manufacturer.charAt(0).toUpperCase() + manufacturer.slice(1)
      : '';

    if (cleanBrand && !chosenModel.toLowerCase().startsWith(cleanBrand.toLowerCase())) {
      return `${cleanBrand} ${chosenModel}`;
    }
    return chosenModel;
  } catch (e) {
    return deviceId;
  }
}

function getDeviceWifiIp(adb, deviceId) {
  try {
    const routeOut = execSync(`"${adb}" -s ${deviceId} shell ip route`).toString();
    const wlanMatch = routeOut.match(/wlan\d+.*src\s+(\d+\.\d+\.\d+\.\d+)/);
    if (wlanMatch) return wlanMatch[1];

    const anySrcMatch = routeOut.match(/src\s+(\d+\.\d+\.\d+\.\d+)/);
    if (anySrcMatch) return anySrcMatch[1];
  } catch (e) {}

  try {
    const addrOut = execSync(`"${adb}" -s ${deviceId} shell ip -f inet addr show wlan0`).toString();
    const inetMatch = addrOut.match(/inet\s+(\d+\.\d+\.\d+\.\d+)/);
    if (inetMatch) return inetMatch[1];
  } catch (e) {}

  return null;
}

function isDeviceConnected(deviceId) {
  if (!deviceId) return false;
  try {
    const adb = getAdbExecutable();
    const output = execSync(`"${adb}" devices`).toString();
    const lines = output.split('\n').slice(1);
    return lines.some(line => {
      const parts = line.trim().split(/\s+/);
      return parts.length >= 2 && parts[0] === deviceId && parts[1] === 'device';
    });
  } catch (e) {
    return false;
  }
}

function runAdbAsync(args) {
  return new Promise((resolve, reject) => {
    const adb = getAdbExecutable();
    const proc = spawn(adb, args);
    let stdout = '';
    let stderr = '';

    proc.stdout.on('data', (data) => { stdout += data.toString(); });
    proc.stderr.on('data', (data) => { stderr += data.toString(); });

    proc.on('close', (code) => {
      if (code === 0) {
        resolve(stdout.trim());
      } else {
        reject(new Error((stderr || stdout || `ADB exited with code ${code}`).trim()));
      }
    });

    proc.on('error', (err) => reject(err));
  });
}

// --- Binary Control Socket Builders (scrcpy 5.0.1 wire protocol) ---

function sendControlMessage(buf) {
  if (controlSocket && !controlSocket.destroyed && controlSocket.writable) {
    controlSocket.write(buf);
  }
}

function sendBinaryTouch({ action, pointerId = 1n, x, y, width, height, pressure = 1.0, buttons = 0 }) {
  const safeW = Math.max(1, Math.min(65535, Math.round(width || 1080)));
  const safeH = Math.max(1, Math.min(65535, Math.round(height || 2400)));
  const safeX = Math.max(0, Math.min(safeW, Math.round(x || 0)));
  const safeY = Math.max(0, Math.min(safeH, Math.round(y || 0)));

  const buf = Buffer.alloc(32);
  buf.writeUInt8(SC_CONTROL_MSG_TYPE_INJECT_TOUCH_EVENT, 0);
  buf.writeUInt8(action, 1);
  buf.writeBigUInt64BE(BigInt(pointerId), 2);
  buf.writeInt32BE(safeX, 10);
  buf.writeInt32BE(safeY, 14);
  buf.writeUInt16BE(safeW, 18);
  buf.writeUInt16BE(safeH, 20);
  buf.writeUInt16BE(
    action === AMOTION_EVENT_ACTION_UP || action === AMOTION_EVENT_ACTION_POINTER_UP
      ? 0
      : Math.round(pressure * 0xffff),
    22
  );
  buf.writeUInt32BE(buttons, 24);
  buf.writeUInt32BE(action === AMOTION_EVENT_ACTION_UP ? 0 : buttons, 28);
  sendControlMessage(buf);
}

function sendBinaryScroll({ x, y, width, height, hScroll, vScroll }) {
  const safeW = Math.max(1, Math.min(65535, Math.round(width || 1080)));
  const safeH = Math.max(1, Math.min(65535, Math.round(height || 2400)));
  const safeX = Math.max(0, Math.min(safeW, Math.round(x || 0)));
  const safeY = Math.max(0, Math.min(safeH, Math.round(y || 0)));

  const clampUnit = (v) => Math.max(-1, Math.min(1, v));
  const toFixed16 = (v) => Math.max(-32768, Math.min(32767, Math.round(clampUnit(v) * 32767)));

  const buf = Buffer.alloc(21);
  buf.writeUInt8(SC_CONTROL_MSG_TYPE_INJECT_SCROLL_EVENT, 0);
  buf.writeInt32BE(safeX, 1);
  buf.writeInt32BE(safeY, 5);
  buf.writeUInt16BE(safeW, 9);
  buf.writeUInt16BE(safeH, 11);
  buf.writeInt16BE(toFixed16(hScroll), 13);
  buf.writeInt16BE(toFixed16(vScroll), 15);
  buf.writeUInt32BE(0, 17);
  sendControlMessage(buf);
}

function sendBinaryKeycode(keycode, repeat = 0, metastate = 0) {
  const down = Buffer.alloc(14);
  down.writeUInt8(SC_CONTROL_MSG_TYPE_INJECT_KEYCODE, 0);
  down.writeUInt8(0, 1);
  down.writeInt32BE(keycode, 2);
  down.writeInt32BE(repeat, 6);
  down.writeInt32BE(metastate, 10);

  const up = Buffer.alloc(14);
  up.writeUInt8(SC_CONTROL_MSG_TYPE_INJECT_KEYCODE, 0);
  up.writeUInt8(1, 1);
  up.writeInt32BE(keycode, 2);
  up.writeInt32BE(0, 6);
  up.writeInt32BE(metastate, 10);

  sendControlMessage(down);
  sendControlMessage(up);
}

function sendBinaryText(text) {
  if (!text) return;
  const textBytes = Buffer.from(text, 'utf8');
  const buf = Buffer.alloc(5 + textBytes.length);
  buf.writeUInt8(SC_CONTROL_MSG_TYPE_INJECT_TEXT, 0);
  buf.writeUInt32BE(textBytes.length, 1);
  textBytes.copy(buf, 5);
  sendControlMessage(buf);
}

function sendBinaryClipboard(text, paste = true) {
  if (!text) return;
  const textBytes = Buffer.from(text, 'utf8');
  const buf = Buffer.alloc(14 + textBytes.length);
  buf.writeUInt8(SC_CONTROL_MSG_TYPE_SET_CLIPBOARD, 0);
  buf.writeBigUInt64BE(0n, 1);
  buf.writeUInt8(paste ? 1 : 0, 9);
  buf.writeUInt32BE(textBytes.length, 10);
  textBytes.copy(buf, 14);
  sendControlMessage(buf);
}

function sendDisplayPower(on) {
  const buf = Buffer.alloc(2);
  buf.writeUInt8(SC_CONTROL_MSG_TYPE_SET_DISPLAY_POWER, 0);
  buf.writeUInt8(on ? 1 : 0, 1);
  sendControlMessage(buf);
}

// --- Video & Audio Stream Parsers ---

function containsVideoSliceNal(buf) {
  for (let i = 0; i < buf.length - 4; i++) {
    let nalOffset = -1;
    if (buf[i] === 0 && buf[i + 1] === 0 && buf[i + 2] === 0 && buf[i + 3] === 1) {
      nalOffset = i + 4;
    } else if (buf[i] === 0 && buf[i + 1] === 0 && buf[i + 2] === 1) {
      nalOffset = i + 3;
    }
    if (nalOffset !== -1 && nalOffset < buf.length) {
      const nalType = buf[nalOffset] & 0x1f;
      if (nalType === 1 || nalType === 5) {
        return true;
      }
    }
  }
  return false;
}

function attachVideoSocketParser(socket) {
  let rxBuffer = Buffer.alloc(0);
  let headerParsed = false;
  let expectedPayloadSize = null;
  let expectedIsConfig = false;
  let expectedIsKeyFrame = false;
  let expectedPtsUs = 0;
  let cachedSpsPps = null;
  let frameCount = 0;

  socket.on('data', (chunk) => {
    rxBuffer = Buffer.concat([rxBuffer, chunk]);

    // scrcpy-server 5.0.1 video header (80 bytes):
    // [0..63]  64-byte device name
    // [64..67] 4-byte codecId ("h264")
    // [68..71] 4-byte reserved/flags (0x80000000)
    // [72..75] uint32BE width
    // [76..79] uint32BE height
    if (!headerParsed) {
      if (rxBuffer.length < 80) return;
      const devName = rxBuffer.subarray(0, 64).toString('utf8').replace(/\0.*$/, '');
      const codecId = rxBuffer.subarray(64, 68).toString('ascii').replace(/\0.*$/, '');
      const width = rxBuffer.readUInt32BE(72);
      const height = rxBuffer.readUInt32BE(76);
      rxBuffer = rxBuffer.subarray(80);
      headerParsed = true;

      console.log(`[OmniMirror Video] Connected to "${devName}" (${codecId} ${width}x${height})`);
      if (width > 0 && width <= 16384 && height > 0 && height <= 16384) {
        currentVideoSize = { width, height };
        if (mainWindow && !mainWindow.isDestroyed()) {
          mainWindow.webContents.send('video-dimensions', currentVideoSize);
        }
      }
    }

    // Framed H.264 packets starting at byte 80:
    // [0..7]  uint64BE PTS/flags (bit 63 = config packet, bit 62 = keyframe, lower 62 bits = PTS in µs)
    // [8..11] uint32BE payload length
    while (true) {
      if (expectedPayloadSize === null) {
        if (rxBuffer.length < 12) break;
        const ptsAndFlags = rxBuffer.readBigUInt64BE(0);
        expectedIsConfig = (ptsAndFlags & (1n << 63n)) !== 0n;
        expectedIsKeyFrame = (ptsAndFlags & (1n << 62n)) !== 0n;
        expectedPtsUs = Number(ptsAndFlags & ((1n << 62n) - 1n));
        expectedPayloadSize = rxBuffer.readUInt32BE(8);
        rxBuffer = rxBuffer.subarray(12);
      }

      if (rxBuffer.length < expectedPayloadSize) break;

      const nalPayload = rxBuffer.subarray(0, expectedPayloadSize);
      rxBuffer = rxBuffer.subarray(expectedPayloadSize);
      const isConfig = expectedIsConfig;
      const isKeyFrame = expectedIsKeyFrame;
      const ptsUs = expectedPtsUs;
      expectedPayloadSize = null;
      expectedIsConfig = false;
      expectedIsKeyFrame = false;

      if (nalPayload.length === 0) continue;

      // Buffer SPS/PPS parameter sets until an actual video slice (IDR/P-frame) arrives
      if (isConfig || !containsVideoSliceNal(nalPayload)) {
        cachedSpsPps = Buffer.from(nalPayload);
        console.log(`[OmniMirror Video] Cached SPS/PPS config (${cachedSpsPps.length}B)`);
        continue;
      }

      if (mainWindow && !mainWindow.isDestroyed()) {
        let outBuf;
        let effectiveKeyFrame = isKeyFrame;
        if (cachedSpsPps) {
          outBuf = Buffer.concat([cachedSpsPps, nalPayload]);
          cachedSpsPps = null;
          effectiveKeyFrame = true;
        } else {
          outBuf = Buffer.from(nalPayload);
        }
        frameCount++;
        if (frameCount === 1) {
          console.log(`[OmniMirror Video] Sending first H.264 frame (${outBuf.length}B, key=${effectiveKeyFrame})`);
        }
        mainWindow.webContents.send('h264-frame', {
          data: outBuf,
          isKeyFrame: effectiveKeyFrame,
          timestamp: ptsUs
        });
      }
    }
  });

  socket.on('error', (err) => {
    console.error('[OmniMirror Video] Socket error:', err.message);
  });
}

function attachDedicatedAudioSocketParser(socket) {
  let rxBuffer = Buffer.alloc(0);
  let headerParsed = false;
  let expectedPayloadSize = null;
  let expectedIsConfig = false;

  socket.on('data', (chunk) => {
    rxBuffer = Buffer.concat([rxBuffer, chunk]);

    if (!headerParsed) {
      if (rxBuffer.length < 68) return;
      const devName = rxBuffer.subarray(0, 64).toString('utf8').replace(/\0.*$/, '');
      const codecId = rxBuffer.subarray(64, 68).toString('ascii').replace(/\0.*$/, '');
      rxBuffer = rxBuffer.subarray(68);
      headerParsed = true;
      console.log(`[OmniMirror Audio] Stream ready on "${devName}" (codec: ${codecId})`);
    }

    while (true) {
      if (expectedPayloadSize === null) {
        if (rxBuffer.length < 12) break;
        const ptsHigh = rxBuffer.readUInt32BE(0);
        expectedIsConfig = (ptsHigh & 0x80000000) !== 0;
        expectedPayloadSize = rxBuffer.readUInt32BE(8);
        rxBuffer = rxBuffer.subarray(12);
      }

      if (rxBuffer.length < expectedPayloadSize) break;

      const pcmPayload = rxBuffer.subarray(0, expectedPayloadSize);
      rxBuffer = rxBuffer.subarray(expectedPayloadSize);
      const isConfig = expectedIsConfig;
      expectedPayloadSize = null;
      expectedIsConfig = false;

      if (isConfig) continue;

      if (pcmPayload.length > 0 && mainWindow && !mainWindow.isDestroyed()) {
        mainWindow.webContents.send('pcm-audio-chunk', Buffer.from(pcmPayload));
      }
    }
  });

  socket.on('error', (err) => {
    console.error('[OmniMirror Audio] Socket error:', err.message);
  });
}

function refreshRotatedVideoDimensions(deviceId) {
  try {
    const adb = getAdbExecutable();
    const output = execSync(`"${adb}" -s ${deviceId} shell dumpsys window displays`, { timeout: 1000 }).toString();
    const match = output.match(/mRotation=(\d+)/);
    if (match) {
      const rotVal = parseInt(match[1], 10);
      const isLandscape = (rotVal === 1 || rotVal === 3);
      const shortEdge = Math.min(currentVideoSize.width, currentVideoSize.height);
      const longEdge = Math.max(currentVideoSize.width, currentVideoSize.height);
      const newW = isLandscape ? longEdge : shortEdge;
      const newH = isLandscape ? shortEdge : longEdge;

      if (newW > 0 && newW <= 16384 && newH > 0 && newH <= 16384 &&
          (newW !== currentVideoSize.width || newH !== currentVideoSize.height)) {
        currentVideoSize = { width: newW, height: newH };
        if (mainWindow && !mainWindow.isDestroyed()) {
          mainWindow.webContents.send('video-dimensions', currentVideoSize);
        }
      }
    }
  } catch (e) {}
}

function stopAudioSession(deviceIdOverride = null) {
  const targetId = deviceIdOverride || activeDeviceId;
  if (audioSocket) {
    try { audioSocket.destroy(); } catch (e) {}
    audioSocket = null;
  }
  if (audioTcpServer) {
    try { audioTcpServer.close(); } catch (e) {}
    audioTcpServer = null;
  }
  if (audioServerProcess) {
    try {
      audioServerProcess.removeAllListeners('close');
      audioServerProcess.kill('SIGKILL');
    } catch (e) {}
    audioServerProcess = null;
  }
  if (targetId && activeAudioReverseSocket) {
    const adb = getAdbExecutable();
    try {
      execSync(`"${adb}" -s ${targetId} reverse --remove ${activeAudioReverseSocket}`, { stdio: 'ignore' });
    } catch (e) {}
    activeAudioReverseSocket = null;
  }
}

function stopScrcpySession(preserveDeviceId = false) {
  const prevDeviceId = activeDeviceId;
  stopAudioSession(prevDeviceId);

  if (!preserveDeviceId) {
    activeDeviceId = null;
  }
  isNotificationsExpanded = false;
  isPhoneScreenOff = false;

  [videoSocket, controlSocket].forEach((sock) => {
    if (sock) {
      try { sock.destroy(); } catch (e) {}
    }
  });
  videoSocket = null;
  controlSocket = null;

  if (scrcpyTcpServer) {
    try { scrcpyTcpServer.close(); } catch (e) {}
    scrcpyTcpServer = null;
  }

  if (scrcpyServerProcess) {
    try {
      scrcpyServerProcess.removeAllListeners('close');
      scrcpyServerProcess.kill('SIGKILL');
    } catch (e) {}
    scrcpyServerProcess = null;
  }

  if (prevDeviceId) {
    const adb = getAdbExecutable();
    if (activeReverseSocket) {
      try {
        execSync(`"${adb}" -s ${prevDeviceId} reverse --remove ${activeReverseSocket}`, { stdio: 'ignore' });
      } catch (e) {}
      activeReverseSocket = null;
    }
    try {
      execSync(`"${adb}" -s ${prevDeviceId} shell rm -f /data/local/tmp/scrcpy-server.jar`, { stdio: 'ignore' });
    } catch (e) {}
  }
}

async function startUnifiedScrcpySession(deviceId) {
  stopScrcpySession(true);
  activeDeviceId = deviceId;

  const adb = getAdbExecutable();
  const serverLocalPath = getScrcpyServerPath();

  if (!fs.existsSync(serverLocalPath)) {
    throw new Error('scrcpy-server not found in bin/. Place scrcpy-server 5.0.1 in bin/.');
  }

  let maxSize = 1600;
  let videoBitRate = 8000000;
  if (currentStreamQuality === 'high') {
    maxSize = 2400;
    videoBitRate = 16000000;
  } else if (currentStreamQuality === 'low') {
    maxSize = 1024;
    videoBitRate = 4000000;
  }

  const remoteJar = '/data/local/tmp/scrcpy-server.jar';
  const scidNum = Math.floor(Math.random() * 0x7ffffffe) + 1;
  const scid = scidNum.toString(16).padStart(8, '0');
  const socketName = `scrcpy_${scid}`;

  try {
    execSync(`"${adb}" -s ${deviceId} reverse --remove-all`, { stdio: 'ignore' });
  } catch (e) {}

  let connectionIndex = 0;
  await new Promise((resolve, reject) => {
    scrcpyTcpServer = net.createServer((socket) => {
      socket.setNoDelay(true);
      connectionIndex++;
      console.log(`[OmniMirror] Accepted socket #${connectionIndex}/2`);

      if (connectionIndex === 1) {
        videoSocket = socket;
        attachVideoSocketParser(socket);
      } else if (connectionIndex === 2) {
        controlSocket = socket;
        console.log('[OmniMirror Control] Binary control socket connected');
      }
    });

    scrcpyTcpServer.once('error', reject);
    scrcpyTcpServer.listen(SCRCPY_PORT, '127.0.0.1', resolve);
  });

  await runAdbAsync(['-s', deviceId, 'push', serverLocalPath, remoteJar]);
  await runAdbAsync(['-s', deviceId, 'reverse', `localabstract:${socketName}`, `tcp:${SCRCPY_PORT}`]);
  activeReverseSocket = `localabstract:${socketName}`;

  const serverArgs = [
    '-s', deviceId,
    'shell',
    `CLASSPATH=${remoteJar}`,
    'app_process',
    '/',
    'com.genymobile.scrcpy.Server',
    SCRCPY_SERVER_VERSION,
    `scid=${scid}`,
    'log_level=info',
    'video=true',
    'video_codec=h264',
    `max_size=${maxSize}`,
    `video_bit_rate=${videoBitRate}`,
    'max_fps=60',
    'audio=false',
    'control=true',
    'cleanup=false'
  ];

  let serverLogs = '';
  scrcpyServerProcess = spawn(adb, serverArgs, {
    stdio: ['ignore', 'pipe', 'pipe']
  });

  scrcpyServerProcess.stdout.on('data', (data) => {
    const msg = data.toString().trim();
    serverLogs += msg + '\n';
    console.log('[scrcpy-server]', msg);
  });

  scrcpyServerProcess.stderr.on('data', (data) => {
    const msg = data.toString().trim();
    serverLogs += msg + '\n';
    console.error('[scrcpy-server err]', msg);
  });

  scrcpyServerProcess.on('close', (code) => {
    if (activeDeviceId === deviceId && mainWindow && !mainWindow.isDestroyed()) {
      if (!isDeviceConnected(deviceId)) {
        stopScrcpySession(false);
        mainWindow.webContents.send('device-disconnected');
      } else {
        const lastLine = serverLogs.trim().split('\n').pop() || `Server exited (code ${code})`;
        mainWindow.webContents.send('stream-error', lastLine);
      }
    }
  });
}

async function startDedicatedAudioSession(deviceId) {
  stopAudioSession(deviceId);

  const adb = getAdbExecutable();
  const serverLocalPath = getScrcpyServerPath();
  const remoteJar = '/data/local/tmp/scrcpy-server.jar';

  if (!fs.existsSync(serverLocalPath)) {
    throw new Error('scrcpy-server not found in bin/.');
  }

  const scidNum = Math.floor(Math.random() * 0x7ffffffe) + 1;
  const scid = scidNum.toString(16).padStart(8, '0');
  const socketName = `scrcpy_${scid}`;

  await new Promise((resolve, reject) => {
    audioTcpServer = net.createServer((socket) => {
      socket.setNoDelay(true);
      audioSocket = socket;
      attachDedicatedAudioSocketParser(socket);
    });
    audioTcpServer.once('error', reject);
    audioTcpServer.listen(SCRCPY_AUDIO_PORT, '127.0.0.1', resolve);
  });

  await runAdbAsync(['-s', deviceId, 'push', serverLocalPath, remoteJar]);
  await runAdbAsync(['-s', deviceId, 'reverse', `localabstract:${socketName}`, `tcp:${SCRCPY_AUDIO_PORT}`]);
  activeAudioReverseSocket = `localabstract:${socketName}`;

  const audioArgs = [
    '-s', deviceId,
    'shell',
    `CLASSPATH=${remoteJar}`,
    'app_process',
    '/',
    'com.genymobile.scrcpy.Server',
    SCRCPY_SERVER_VERSION,
    `scid=${scid}`,
    'log_level=info',
    'video=false',
    'audio=true',
    'audio_source=output',
    'audio_codec=raw',
    'control=false',
    'cleanup=false'
  ];

  audioServerProcess = spawn(adb, audioArgs, {
    stdio: ['ignore', 'pipe', 'pipe']
  });

  audioServerProcess.stderr.on('data', (data) => {
    console.error('[scrcpy-audio err]', data.toString().trim());
  });
}

// --- IPC Handlers ---

ipcMain.handle('scan-devices', async () => {
  try {
    const adb = getAdbExecutable();
    const output = execSync(`"${adb}" devices`).toString();
    const lines = output.split('\n').slice(1);
    const devices = [];

    lines.forEach(line => {
      const parts = line.trim().split(/\s+/);
      if (parts.length >= 2 && parts[1] === 'device') {
        const id = parts[0];
        const name = getDeviceDisplayName(adb, id);
        const isWireless = id.includes(':');
        devices.push({ id, name, status: parts[1], isWireless });
      }
    });
    return { success: true, devices };
  } catch (error) {
    return { success: false, error: error.message };
  }
});

ipcMain.handle('enable-wireless-mode', async (event, deviceId) => {
  try {
    if (deviceId.includes(':')) {
      return { success: true, wirelessId: deviceId, alreadyWireless: true };
    }

    const adb = getAdbExecutable();
    const ip = getDeviceWifiIp(adb, deviceId);

    if (!ip) {
      return {
        success: false,
        error: 'Could not detect phone Wi-Fi IP. Ensure your phone is connected to the same Wi-Fi network as your Mac.'
      };
    }

    if (activeDeviceId === deviceId) {
      stopScrcpySession(true);
    }

    await runAdbAsync(['-s', deviceId, 'tcpip', '5555']);
    await new Promise(resolve => setTimeout(resolve, 1200));

    const wirelessId = `${ip}:5555`;
    const connectOut = await runAdbAsync(['connect', wirelessId]);

    if (
      connectOut.toLowerCase().includes('unable') ||
      connectOut.toLowerCase().includes('failed') ||
      connectOut.toLowerCase().includes('refused')
    ) {
      return { success: false, error: connectOut };
    }

    return { success: true, wirelessId, ip };
  } catch (error) {
    return { success: false, error: error.message };
  }
});

ipcMain.handle('connect-wireless-ip', async (event, rawAddress) => {
  try {
    const cleaned = (rawAddress || '').trim();
    if (!cleaned) {
      return { success: false, error: 'Please enter a valid IP address.' };
    }
    const target = cleaned.includes(':') ? cleaned : `${cleaned}:5555`;
    const connectOut = await runAdbAsync(['connect', target]);

    if (
      connectOut.toLowerCase().includes('connected to') ||
      connectOut.toLowerCase().includes('already connected')
    ) {
      return { success: true, wirelessId: target, message: connectOut };
    }
    return { success: false, error: connectOut || 'Failed to connect to IP' };
  } catch (error) {
    return { success: false, error: error.message };
  }
});

ipcMain.handle('get-screen-size', async (event, deviceId) => {
  try {
    const adb = getAdbExecutable();
    const output = execSync(`"${adb}" -s ${deviceId} shell wm size`).toString();
    const overrideMatch = output.match(/Override size:\s*(\d+)x(\d+)/);
    const physicalMatch = output.match(/Physical size:\s*(\d+)x(\d+)/);
    const match = overrideMatch || physicalMatch;

    if (match) {
      cachedDeviceSize = { width: parseInt(match[1], 10), height: parseInt(match[2], 10) };
      currentVideoSize = { ...cachedDeviceSize };
      return cachedDeviceSize;
    }
  } catch (e) {
    console.error('Failed to get screen size:', e);
  }
  return cachedDeviceSize;
});

ipcMain.on('set-quality', (event, quality) => {
  currentStreamQuality = quality;
});

ipcMain.handle('start-stream', async (event, deviceId) => {
  try {
    await startUnifiedScrcpySession(deviceId);
    return { success: true };
  } catch (error) {
    return { success: false, error: error.message };
  }
});

ipcMain.on('stop-stream', () => {
  stopScrcpySession(false);
});

ipcMain.handle('start-audio', async (event, deviceId) => {
  try {
    await startDedicatedAudioSession(deviceId);
    return { success: true };
  } catch (error) {
    return { success: false, error: error.message };
  }
});

ipcMain.handle('stop-audio', async (event, deviceId) => {
  stopAudioSession(deviceId);
  return { success: true };
});

ipcMain.on('binary-touch', (event, payload) => {
  const actionMap = {
    'down': AMOTION_EVENT_ACTION_DOWN,
    'move': AMOTION_EVENT_ACTION_MOVE,
    'up': AMOTION_EVENT_ACTION_UP,
    'pointer-down': AMOTION_EVENT_ACTION_POINTER_DOWN,
    'pointer-up': AMOTION_EVENT_ACTION_POINTER_UP
  };
  const action = actionMap[payload.action];
  if (action === undefined) return;

  sendBinaryTouch({
    action,
    pointerId: payload.pointerId || 1,
    x: payload.x,
    y: payload.y,
    width: currentVideoSize.width,
    height: currentVideoSize.height,
    buttons: AMOTION_EVENT_BUTTON_PRIMARY
  });
});

ipcMain.on('binary-scroll', (event, payload) => {
  sendBinaryScroll({
    x: payload.x,
    y: payload.y,
    width: currentVideoSize.width,
    height: currentVideoSize.height,
    hScroll: payload.hScroll || 0,
    vScroll: payload.vScroll || 0
  });
});

ipcMain.on('text-input', (event, text) => {
  if (!text) return;
  const parts = text.split(/\r?\n/);
  parts.forEach((part, idx) => {
    if (part.length > 0) {
      sendBinaryText(part);
    }
    if (idx < parts.length - 1) {
      sendBinaryKeycode(66);
    }
  });
});

ipcMain.on('sync-clipboard', (event, text) => {
  if (text) {
    sendBinaryClipboard(text, true);
  }
});

ipcMain.handle('toggle-notifications', async () => {
  isNotificationsExpanded = !isNotificationsExpanded;
  const msgType = isNotificationsExpanded
    ? SC_CONTROL_MSG_TYPE_EXPAND_NOTIFICATION_PANEL
    : SC_CONTROL_MSG_TYPE_COLLAPSE_PANELS;
  sendControlMessage(Buffer.from([msgType]));
  return { success: true, expanded: isNotificationsExpanded };
});

ipcMain.handle('toggle-rotation', async () => {
  sendControlMessage(Buffer.from([SC_CONTROL_MSG_TYPE_ROTATE_DEVICE]));
  setTimeout(() => {
    if (activeDeviceId) refreshRotatedVideoDimensions(activeDeviceId);
  }, 350);
  return { success: true };
});

ipcMain.handle('toggle-screen-power', async () => {
  isPhoneScreenOff = !isPhoneScreenOff;
  sendDisplayPower(!isPhoneScreenOff);
  return { success: true, screenOff: isPhoneScreenOff };
});

ipcMain.handle('send-key', async (event, { keycode }) => {
  if (keycode === 3 || keycode === 4) isNotificationsExpanded = false;
  if (keycode === 4) {
    const down = Buffer.from([SC_CONTROL_MSG_TYPE_BACK_OR_SCREEN_ON, 0]);
    const up = Buffer.from([SC_CONTROL_MSG_TYPE_BACK_OR_SCREEN_ON, 1]);
    sendControlMessage(down);
    sendControlMessage(up);
  } else {
    sendBinaryKeycode(keycode);
  }
  return { success: true };
});

ipcMain.handle('handle-dropped-file', async (event, { deviceId, filePath }) => {
  try {
    const fileName = path.basename(filePath);
    const ext = path.extname(filePath).toLowerCase();

    if (ext === '.apk') {
      await runAdbAsync(['-s', deviceId, 'install', '-r', filePath]);
      return { success: true, action: 'install', fileName };
    } else {
      const remoteDir = '/storage/emulated/0/Download';
      const remoteDest = `${remoteDir}/${fileName}`;

      await runAdbAsync(['-s', deviceId, 'shell', 'mkdir', '-p', remoteDir]);
      await runAdbAsync(['-s', deviceId, 'push', filePath, remoteDest]);

      const escapedDest = remoteDest.replace(/(["\s'$`\\])/g, '\\$1');
      await runAdbAsync(['-s', deviceId, 'shell', `touch ${escapedDest}`]);

      const fileUri = `file://${encodeURI(remoteDest)}`;
      await runAdbAsync([
        '-s', deviceId,
        'shell',
        'am', 'broadcast',
        '-a', 'android.intent.action.MEDIA_SCANNER_SCAN_FILE',
        '-d', fileUri
      ]);

      return { success: true, action: 'push', fileName, remoteDest };
    }
  } catch (error) {
    return { success: false, error: error.message };
  }
});

ipcMain.handle('take-screenshot', async (event, deviceId) => {
  try {
    const adb = getAdbExecutable();
    const desktopPath = app.getPath('desktop');
    const filename = `Screenshot_${Date.now()}.png`;
    const localFilePath = path.join(desktopPath, filename);

    const pngBuffer = execSync(`"${adb}" -s ${deviceId} exec-out screencap -p`, {
      maxBuffer: 25 * 1024 * 1024
    });
    fs.writeFileSync(localFilePath, pngBuffer);

    return { success: true, path: localFilePath };
  } catch (error) {
    return { success: false, error: error.message };
  }
});

ipcMain.handle('start-recording', async (event, deviceId) => {
  try {
    const adb = getAdbExecutable();
    const desktopPath = app.getPath('desktop');
    const filename = `Recording_${Date.now()}.mp4`;
    const localFilePath = path.join(desktopPath, filename);

    recordingProcess = spawn(adb, [
      '-s', deviceId,
      'shell', 'screenrecord',
      '--bit-rate', '8000000',
      '/sdcard/omnimirror_rec.mp4'
    ]);

    return { success: true, filePath: localFilePath, deviceId };
  } catch (error) {
    return { success: false, error: error.message };
  }
});

ipcMain.handle('stop-recording', async (event, { deviceId, filePath }) => {
  try {
    const adb = getAdbExecutable();
    if (recordingProcess) {
      try {
        execSync(`"${adb}" -s ${deviceId} shell pkill -l SIGINT screenrecord`);
      } catch (e) {
        recordingProcess.kill('SIGINT');
      }
      recordingProcess = null;
    }
    await new Promise(resolve => setTimeout(resolve, 1500));
    execSync(`"${adb}" -s ${deviceId} pull /sdcard/omnimirror_rec.mp4 "${filePath}"`);
    execSync(`"${adb}" -s ${deviceId} shell rm /sdcard/omnimirror_rec.mp4`);
    return { success: true, path: filePath };
  } catch (error) {
    return { success: false, error: error.message };
  }
});
