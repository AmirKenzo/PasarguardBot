.DEFAULT_GOAL := help
.PHONY: help build frontend run test fmt lint clean clean-all \
	setup-service install-service enable-service disable-service remove-service \
	start-service stop-service restart-service status-service \
	logs-service logs-follow logs-all logs-app

SERVICE_NAME = PasarguardBot
SERVICE_FILE = /etc/systemd/system/$(SERVICE_NAME).service
LOG_LINES ?= 500

define SERVICE_UNIT
[Unit]
Description=$(SERVICE_NAME) Telegram Bot
After=network.target
Wants=network.target

[Service]
Type=simple
User=root
WorkingDirectory=$(CURDIR)
ExecStart=$(CURDIR)/target/release/pasarguardbot
Restart=always
RestartSec=10
SyslogIdentifier=$(SERVICE_NAME)

[Install]
WantedBy=multi-user.target
endef
export SERVICE_UNIT

help: ## Show this help
	@awk -F ':.*## ' '/^[a-z-]+:.*## / { printf "  make %-16s %s\n", $$1, $$2 }' $(MAKEFILE_LIST)

build: frontend ## Build the web app and the release binary
	cargo build --release --locked

frontend: ## Build the web app into frontend/dist
	cd frontend && bun install --frozen-lockfile && bun run build

run: ## Run the bot in the foreground
	cargo run --release

test: ## Run the tests (TEST_DATABASE_URL and TEST_REDIS_URL enable the database ones)
	cargo test --workspace

fmt: ## Format the code
	cargo fmt --all

lint: ## Check formatting and run Clippy, as CI does
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings

clean: ## Remove build output
	cargo clean
	rm -rf frontend/dist docs/.next docs/out docs/.source

clean-all: clean ## clean, plus node_modules
	rm -rf frontend/node_modules docs/node_modules

setup-service: build install-service enable-service start-service ## Build, install, enable and start the service

install-service: ## Create the systemd service
	@echo "$$SERVICE_UNIT" | sudo tee $(SERVICE_FILE) > /dev/null
	sudo systemctl daemon-reload

enable-service: ## Start the service on boot
	sudo systemctl enable $(SERVICE_NAME)

disable-service: ## Do not start the service on boot
	sudo systemctl disable $(SERVICE_NAME)

remove-service: ## Stop and delete the service
	-sudo systemctl disable --now $(SERVICE_NAME)
	sudo rm -f $(SERVICE_FILE)
	sudo systemctl daemon-reload

start-service: ## Start the service
	sudo systemctl start $(SERVICE_NAME)

stop-service: ## Stop the service
	sudo systemctl stop $(SERVICE_NAME)

restart-service: ## Restart the service
	sudo systemctl restart $(SERVICE_NAME)

status-service: ## Show the service status
	sudo systemctl status $(SERVICE_NAME)

logs-service: ## Show the last LOG_LINES journal lines
	sudo journalctl -u $(SERVICE_NAME) -n $(LOG_LINES) --no-pager -o cat

logs-follow: ## Follow the journal
	sudo journalctl -u $(SERVICE_NAME) -f -o cat

logs-all: ## Show the whole journal
	sudo journalctl -u $(SERVICE_NAME) --no-pager -o cat

logs-app: ## Follow logs/app.log
	tail -n $(LOG_LINES) -F logs/app.log
