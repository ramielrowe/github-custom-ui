FROM node:24-alpine
WORKDIR /app
COPY package.json package-lock.json ./
RUN npm ci --omit=dev
COPY src ./src
RUN install -d -o node -g node -m 700 /data
USER node
CMD ["node", "src/main.ts"]
