import { mount } from 'svelte';
import App from './App.svelte';
import '@fontsource-variable/noto-sans-kr';
import '@fontsource-variable/space-grotesk';
import '@fontsource-variable/jetbrains-mono';
import './app.css';

mount(App, { target: document.getElementById('app')! });
