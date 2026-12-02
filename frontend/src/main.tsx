import React from 'react';
import ReactDOM from 'react-dom/client';
import { App } from './App';
import { installGlobalImeGuards } from './utils/ime';
import './index.css';

installGlobalImeGuards();

ReactDOM.createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>
);
