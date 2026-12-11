//! Poprysm reads --config-file before it opens the wallet or contacts the beacon.
//! Hold one incomplete, empty YAML mapping on loopback. Completing it releases the
//! original process onto its normal endpoints; an interrupted response fails to parse.
use anyhow::{Context, Result};
use std::{
    net::Ipv4Addr,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    time::timeout,
};

pub(crate) struct StartupConfig {
    listener: TcpListener,
    path: String,
}

impl StartupConfig {
    pub async fn bind() -> Result<Self> {
        let mut nonce = [0; 24];
        getrandom::getrandom(&mut nonce)
            .map_err(|e| anyhow::anyhow!("검증자 대기 주소 생성 실패: {e}"))?;
        Ok(Self {
            listener: TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?,
            path: format!("/{}", hex::encode(nonce)),
        })
    }

    pub fn url(&self) -> Result<String> {
        Ok(format!(
            "http://{}{}",
            self.listener.local_addr()?,
            self.path
        ))
    }

    pub async fn handshake(self) -> Result<ValidatorGate> {
        timeout(Duration::from_secs(10), self.accept_client())
            .await
            .context("검증자 프로세스의 시작 대기 응답 시간이 초과되었습니다")?
    }

    async fn accept_client(self) -> Result<ValidatorGate> {
        let request = format!("GET {} HTTP/1.1\r\n", self.path);
        loop {
            let (mut stream, _) = self.listener.accept().await?;
            let read = requested_config(&mut stream, &request);
            if !matches!(timeout(Duration::from_secs(1), read).await, Ok(Ok(true))) {
                continue;
            }
            let response = concat!(
                "HTTP/1.1 200 OK\r\n",
                "Content-Length: 3\r\n",
                "Content-Type: application/yaml\r\n",
                "Connection: close\r\n\r\n{"
            );
            stream.write_all(response.as_bytes()).await?;
            return Ok(ValidatorGate {
                stream,
                next_check: Instant::now(),
            });
        }
    }
}

// Read only the request line and headers of this single local GET.
async fn requested_config(stream: &mut TcpStream, expected: &str) -> std::io::Result<bool> {
    let mut reader = BufReader::new(stream.take(8192));
    let mut line = String::new();
    reader.read_line(&mut line).await?;
    if line != expected {
        return Ok(false);
    }
    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            return Ok(false);
        }
        if line == "\r\n" {
            return Ok(true);
        }
    }
}

pub(crate) struct ValidatorGate {
    stream: TcpStream,
    pub next_check: Instant,
}

impl ValidatorGate {
    pub async fn release(mut self) -> Result<()> {
        self.stream
            .write_all(b"}\n")
            .await
            .context("검증자 시작 설정 전달 실패")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dropping_a_pending_config_interrupts_the_read() -> Result<()> {
        let config = StartupConfig::bind().await?;
        let url = config.url()?;
        let request = tokio::spawn(async move {
            crate::probe::client()?
                .get(url)
                .send()
                .await?
                .bytes()
                .await
                .map_err(anyhow::Error::from)
        });
        let gate = config.handshake().await?;
        assert!(!request.is_finished());
        drop(gate);
        assert!(request.await?.is_err());
        Ok(())
    }
}
