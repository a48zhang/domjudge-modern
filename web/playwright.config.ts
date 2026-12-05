import {defineConfig} from '@playwright/test'
export default defineConfig({
 testDir:'./tests',
 use:{baseURL:'http://127.0.0.1:4174', launchOptions:{executablePath:process.env.CHROMIUM_PATH}},
 webServer:{command:`${process.env.DJ_WEB_REAL_API?'npm run dev':'npm run dev:mock'} -- --host 127.0.0.1 --port 4174 --strictPort`,env:{VITE_DEV_API:process.env.DJ_WEB_REAL_API??'http://127.0.0.1:9000'},url:'http://127.0.0.1:4174',reuseExistingServer:!process.env.CI},
})
