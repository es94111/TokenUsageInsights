// 在樣式載入前套用主題，避免畫面閃爍。獨立成檔案，頁面才能禁止行內程式。
document.documentElement.setAttribute('data-theme', localStorage.getItem('theme') || 'dark');
