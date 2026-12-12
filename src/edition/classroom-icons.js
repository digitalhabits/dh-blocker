// Logos for the well-known apps a classroom can name, shown beside the app's
// name on the join screen. An app with no file here is shown by name alone.
const FILES = import.meta.glob('./classroom-icons/*.{png,svg}', { eager: true, query: '?url', import: 'default' });

const ICONS = {
    'Google Chrome': 'google-chrome.png', Safari: 'safari.png', 'Microsoft Edge': 'microsoft-edge.png', Firefox: 'firefox.png',
    Brave: 'brave.svg', Opera: 'opera.svg', Arc: 'arc.svg', 'Microsoft Word': 'microsoft-word.png',
    'Microsoft Excel': 'microsoft-excel.png', 'Microsoft PowerPoint': 'microsoft-powerpoint.png', 'Microsoft Outlook': 'microsoft-outlook.png', 'Microsoft Teams': 'microsoft-teams.png',
    Zoom: 'zoom.png', Notes: 'notes.png', Preview: 'preview.png', Calculator: 'calculator.png',
    Notion: 'notion.png', Discord: 'discord.svg', WhatsApp: 'whatsapp.png', Messages: 'messages.png',
    FaceTime: 'facetime.png', Telegram: 'telegram.svg', Signal: 'signal.png',
    Spotify: 'spotify.svg', 'Apple Music': 'apple-music.png', 'Apple TV': 'apple-tv.png', Netflix: 'netflix.svg',
    VLC: 'vlc.svg', Steam: 'steam.svg', Roblox: 'roblox.svg', 'Epic Games Launcher': 'epic-games-launcher.svg',
    Fortnite: 'fortnite.svg', 'League of Legends': 'league-of-legends.svg', Valorant: 'valorant.svg', 'Counter-Strike 2': 'counter-strike-2.svg',
    'Battle.net': 'battle-net.svg', Chess: 'chess.png',
};

/** The bundled logo's URL for an app a classroom names, or '' when there is none. */
export function appIconUrl(name) {
    return (ICONS[name] && FILES[`./classroom-icons/${ICONS[name]}`]) || '';
}
