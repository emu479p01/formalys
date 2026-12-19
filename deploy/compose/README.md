# Formalys Home บน Docker Compose (0.6.0)

คู่มือนี้อ่านจบในตัวเองได้ ไม่ต้องเปิดไฟล์อื่นเพื่อเริ่มใช้งาน

ชุดนี้รัน **Formalys Home** ด้วย Docker Compose v2 บนเครื่อง Linux x86_64 ที่ใช้ Docker Engine แบบ rootful

> **สถานะ: DEV sandbox สำหรับข้อมูลสังเคราะห์เท่านั้น**
> ไม่ใช่ production hosting ไม่เชื่อมต่อ EMU ไม่มีการ deploy ไปที่ใด และไม่มีการเปิดพอร์ตให้เครือข่ายภายนอก
> อย่านำข้อมูลลูกค้า ข้อมูลจริง หรือ credential จริงมาใช้

---

## 1. ก่อนเริ่ม

| สิ่งที่ต้องมี | วิธีตรวจ |
|---|---|
| Linux x86_64 | `uname -m` ต้องได้ `x86_64` |
| Docker Engine (rootful) และ Compose v2 | `docker compose version` |
| `curl` บนเครื่องโฮสต์ (ใช้ตรวจสุขภาพและดึง CA) | `curl --version` |
| `ssh` (เฉพาะตอนเปิดจากเครื่องอื่น) | `ssh -V` |

**สิทธิ์ Docker เทียบเท่า root** ให้ใช้ `docker` เฉพาะผู้ดูแลที่ไว้ใจได้

ชุดนี้ไม่ต้องติดตั้ง Rust, Node หรือไลบรารีเพิ่มเติม และไม่แก้ไขไฟล์ระบบ เช่น `/etc/hosts` หรือ trust store

---

## 2. เริ่มใช้งานอย่างรวดเร็ว

ทุกคำสั่งในคู่มือนี้ต้องใส่ `-p formalys-home` เสมอ (เหตุผลอยู่ในหัวข้อ 3)

**2.1 เข้าโฟลเดอร์ชุดติดตั้งและเริ่มบริการ**

```bash
cd formalys-compose-0.6.0-linux-x86_64
docker compose -p formalys-home up -d --build --wait
```

คำสั่งนี้ build image, สร้าง volume เก็บข้อมูลถ้ายังไม่มี, รัน `./formalys-home init` (ทำซ้ำได้ ไม่เขียนทับข้อมูลเดิม) แล้วเริ่ม `formalys-web` และรอจนตรวจสุขภาพผ่าน

**2.2 ดึง designer key**

```bash
docker compose -p formalys-home exec -T formalys ./formalys-home key
```

คำสั่งจะพิมพ์ key ออกทางจอ ให้คัดลอกไปเก็บในที่ปลอดภัย (เช่น password manager) **อย่าวางใน chat, ticket หรือไฟล์ที่ซิงก์** และอย่าเขียนลง shell history ที่ใช้ร่วมกัน

**2.3 ดึง CA สาธารณะ**

```bash
docker compose -p formalys-home exec -T formalys cat /data/home/tls/ca.crt > ca.crt
```

ไฟล์ `ca.crt` เป็นใบรับรองสาธารณะเท่านั้น ไม่มี private key

**2.4 ตรวจสุขภาพแบบ verified HTTPS**

```bash
curl --resolve formalys.test:18443:127.0.0.1 \
  --noproxy '*' \
  --cacert ./ca.crt \
  https://formalys.test:18443/api/context
```

ผลที่ถูกต้องคือ

```json
{"env":"DEV","instance":"home","origin":"https://formalys.test:18443"}
```

ถ้าไม่ผ่าน ให้ดูหัวข้อ 10 ห้ามใช้ `curl -k` หรือ `--insecure` เพื่อข้ามการตรวจใบรับรอง

**2.5 เปิดในเบราว์เซอร์ (บนเครื่องโฮสต์เอง)**

1. เพิ่มบรรทัดนี้ในไฟล์ hosts ของเครื่องที่เปิดเบราว์เซอร์:
   ```text
   127.0.0.1 formalys.test
   ```
2. สร้าง browser profile สำหรับทดสอบแยกต่างหาก
3. นำเข้า **เฉพาะ** `ca.crt` เข้า profile นั้น
4. เปิด `https://formalys.test:18443` แล้วลงชื่อเข้าใช้ด้วย key จากข้อ 2.2

---

## 3. ทำไมต้องใช้ `-p formalys-home` ทุกครั้ง

Compose ตั้งชื่อ project จากชื่อโฟลเดอร์ถ้าไม่ระบุเอง และใช้ชื่อนั้นตั้งชื่อ volume เช่น `<project>_state`

- บริการนี้เก็บฐานข้อมูล key รหัส TLS และ backup ไว้ใน named volume ชื่อ **`formalys-home_state`** (ชื่อ project `formalys-home` ต่อด้วยชื่อ volume `state` ใน `compose.yaml`)
- ถ้าเปลี่ยนชื่อโฟลเดอร์ หรือรันโดยไม่ใส่ `-p` Compose อาจสร้าง volume ชื่อใหม่ที่ว่างเปล่า ทำให้ดูเหมือนข้อมูลหาย ทั้งที่ข้อมูลเดิมยังอยู่ใน volume เก่า
- `-p formalys-home` ทำให้ชื่อ volume คงที่ทุกครั้งที่รัน รวมถึงหลังอัปเกรดชุดติดตั้ง

ตรวจชื่อ volume ได้ด้วย

```bash
docker volume ls | grep formalys-home
```

ถ้ารายการไม่ตรงกับ `formalys-home_state` ให้หยุดและตรวจก่อนทำอย่างอื่น

---

## 4. คำสั่งประจำวัน

ทุกคำสั่งเริ่มด้วย `docker compose -p formalys-home`

| งาน | คำสั่ง | หมายเหตุ |
|---|---|---|
| เริ่มหรือ build ใหม่ | `up -d --build --wait` | รัน `init` แบบทำซ้ำได้ ไม่เขียนทับข้อมูล |
| เริ่มอีกครั้งหลังหยุด | `start` หรือ `up -d --wait` | ใช้หลังรีบูตเครื่องด้วย ถ้าคอนเทนเนอร์ไม่ขึ้นเอง |
| ดูสถานะ | `ps` | ตรวจสถานะ health ของบริการ `formalys` |
| ดู log | `logs --tail=100 formalys` | ห้ามวาง log ที่มี key หรือ token ลง chat |
| หยุดชั่วคราว | `stop` | volume ยังอยู่ครบ |
| ลบคอนเทนเนอร์ | `down` | volume ยังอยู่ ใช้ได้ตามปกติ |
| พิมพ์ key | `exec -T formalys ./formalys-home key` | ดูข้อ 2.2 |
| ดึง CA | `exec -T formalys cat /data/home/tls/ca.crt` | ดูข้อ 2.3 |

**ห้ามใช้ `down -v`** คำสั่งนี้ลบ volume ทั้งหมด รวมฐานข้อมูล key รหัส TLS และ backup ที่เก็บไว้ในนั้น ไม่มีทางกู้คืน

---

## 5. การเข้าถึงจากเครื่องอื่นผ่าน SSH

บริการฟังเฉพาะ loopback ของโฮสต์ (`127.0.0.1:18443`) จึงต้องใช้ SSH tunnel วิธีเดียวกับชุด native ทุกประการ

**บนเครื่องโฮสต์ (Home Server)** ไม่ต้องทำอะไรเพิ่ม บริการฟังอยู่แล้ว

**บนเครื่องลูกข่าย** เปิด tunnel:

```bash
ssh -L 127.0.0.1:18443:127.0.0.1:18443 USER@HOME_SERVER
```

แล้วทำดังนี้

1. เพิ่มในไฟล์ hosts ของเครื่องลูกข่าย:
   ```text
   127.0.0.1 formalys.test
   ```
2. คัดลอก **เฉพาะ** `ca.crt` จากข้อ 2.3 มายังเครื่องลูกข่าย ห้ามคัดลอก key ใด ๆ
3. สร้าง browser profile สำหรับทดสอบแยก แล้วนำเข้าเฉพาะ `ca.crt` ไปยัง profile นั้น
4. ตรวจผ่าน tunnel ด้วยคำสั่งนี้ (ตั้งค่า `--cacert` ให้ชี้ไปยังไฟล์ที่คัดลอกมา):
   ```bash
   curl --resolve formalys.test:18443:127.0.0.1 \
     --noproxy '*' \
     --cacert ./ca.crt \
     https://formalys.test:18443/api/context
   ```
5. เปิด `https://formalys.test:18443` ใน profile ที่ทดสอบไว้

ห้ามเปิดพอร์ต 18443 ให้เครือข่ายภายนอก ห้ามตั้ง reverse proxy หรือ port forward อื่น ๆ นอกจาก tunnel นี้

---

## 6. ใบรับรอง CA และ TLS

- ตอน `init` ระบบสร้าง CA ชั่วคราว เซ็นใบรับรองเซิร์ฟเวอร์สำหรับ `formalys.test` แล้ว **ลบ private key ของ CA ทิ้ง**
- ที่เก็บถาวรมีเพียง `ca.crt` (สาธารณะ) และ `server.crt` / `server.key` (ของเซิร์ฟเวอร์ ทั้งสองอยู่ใน volume ภายใต้ `/data/home/tls/`)
- `server.key` เป็นความลับ ห้ามคัดลอกออกจากคอนเทนเนอร์หรือ volume และห้ามนำไปไว้ในอิมเมจหรือ git
- เครื่องที่จะเชื่อถือบริการนี้ต้องนำเข้าเฉพาะ `ca.crt` เข้า browser profile ทดสอบเท่านั้น ห้ามนำเข้าไฟล์อื่น
- ระบบไม่ออกใบรับรองใหม่ให้อัตโนมัติ เมื่อใบรับรองเซิร์ฟเวอร์หมดอายุ ผู้ดูแลต้องตัดสินใจเองว่าจะเริ่ม instance ใหม่ด้วย volume ใหม่หรือไม่ (ดูข้อจำกัดในหัวข้อ 11)
- ห้ามปิดการตรวจใบรับรองทุกกรณี ไม่ว่าจะใช้ `curl -k`, `--insecure` หรือสวิตช์ของเบราว์เซอร์

---

## 7. Backup

Backup ต้องทำขณะบริการหยุดเท่านั้น เพื่อให้ไฟล์ฐานข้อมูลสอดคล้องกัน คำสั่ง backup จะปฏิเสธการทำงานถ้าเซิร์ฟเวอร์ยังทำงานอยู่

**7.1 หยุดบริการ**

```bash
docker compose -p formalys-home stop formalys
```

**7.2 สร้าง backup**

```bash
docker compose -p formalys-home run --rm --no-deps formalys backup
```

ผลลัพธ์จะพิมพ์บรรทัด `backup: <path>` โดย path อยู่ภายใน volume ใต้ `/data/home/backups/formalys-<เวลา UTC>` ซึ่งเป็นรูปแบบเดียวกับชุด native

**7.3 เริ่มบริการกลับ**

```bash
docker compose -p formalys-home up -d --wait
```

**7.4 คัดลอก backup ออกจาก volume (แนะนำ)**

Backup ที่อยู่แค่ใน volume เดียวกันจะหายไปพร้อมกับ volume จึงควรคัดลอกไปเก็บนอกเครื่องหรือบนดิสก์อื่น

```bash
mkdir -p ./offhost-backup
docker run --rm \
  -v formalys-home_state:/data:ro \
  -v "$PWD/offhost-backup:/out" \
  busybox sh -c 'cp -a /data/home/backups/. /out/'
```

> หมายเหตุ: ไฟล์ที่คัดลอกออกมาจะเป็นของ root บนโฮสต์ ให้เปลี่ยนเป็นเจ้าของของผู้ดูแลก่อนเก็บ และขั้นตอนข้อ 7.4 ยังไม่ได้ทดสอบบนเครื่องที่มี Docker daemon จริง (ดูหัวข้อ 12) ก่อนพึ่งพา ให้ทดสอบกับ backup ที่ไม่ใช่ข้อมูลสำคัญก่อน

**ข้อควรระวัง**

- ไฟล์ backup มีฐานข้อมูลและอาจมี key หรือ metadata ที่ละเอียดอ่อน จัดเก็บแบบจำกัดสิทธิ์ (`0600` / `0700`) และห้ามนำเข้า git
- ควรทำ backup ก่อนอัปเกรดทุกครั้ง และก่อนลบหรือย้ายบริการ
- ไม่มีการ backup อัตโนมัติ ผู้ดูแลต้องกำหนดรอบเอง

---

## 8. Restore และ rollback

ใช้เมื่อต้องย้อนข้อมูลกลับ หรือเมื่ออัปเกรดแล้วไม่ผ่าน การ restore จะทับข้อมูลปัจจุบันทั้งหมดที่บันทึกไว้หลัง backup

1. หยุดบริการ: `docker compose -p formalys-home stop formalys`
2. ตรวจ uid/gid ที่ volume ใช้ (uid ของผู้ใช้ `nonroot` ระบุใน `Dockerfile` บรรทัด `USER`):
   ```bash
   docker run --rm -v formalys-home_state:/data busybox stat -c '%u:%g %a' /data/home
   ```
3. คัดลอกไฟล์จาก backup ที่ต้องการกลับเข้า `/data/home/` โดยให้ไฟล์เป็นของ uid/gid ข้อ 2 และมีสิทธิ์ `0600` (ฐานข้อมูลและ sidecar ของ SQLite ถ้ามี) ตัวอย่าง:
   ```bash
   docker run --rm \
     -v formalys-home_state:/data \
     -v "$PWD/offhost-backup:/in:ro" \
     busybox sh -c 'cp /in/<ชื่อโฟลเดอร์ backup>/formalys.db /data/home/formalys.db && chmod 0600 /data/home/formalys.db && chown <uid>:<gid> /data/home/formalys.db'
   ```
   ปรับ `<ชื่อโฟลเดอร์ backup>` และ `<uid>:<gid>` ให้ตรงของจริงก่อนรัน (ถ้ามี `formalys.db-wal` หรือ `-shm` ต้องคัดลอกมาด้วย)
4. ถ้าต้อง rollback เวอร์ชัน ให้นำ package เวอร์ชันเก่ากลับมาและ build ใหม่ (ดูหัวข้อ 9) **ห้ามเปิดฐานข้อมูลที่เวอร์ชันใหม่เปิดแล้วด้วยเวอร์ชันเก่า** ต้อง restore backup ก่อนเสมอ
5. เริ่มบริการ: `docker compose -p formalys-home up -d --build --wait` แล้วตรวจด้วยข้อ 2.4

---

## 9. การอัปเกรด (ไม่มี migration อัตโนมัติ)

ชุดนี้ **ไม่ย้ายข้อมูลเองโดยอัตโนมัติ** เมื่อมีการอัปเกรดไบนารี ผู้ดูแลต้องทำตามลำดับนี้

1. อ่าน release notes และ CHANGELOG ของเวอร์ชันใหม่ เพื่อดูว่ามีการเปลี่ยน schema หรือไม่
2. หยุดบริการและทำ backup ตามหัวข้อ 7 ทุกครั้ง แม้จะไม่แน่ใจว่ามีการเปลี่ยน schema
3. เก็บชุดติดตั้งเก่าไว้ (ทั้งโฟลเดอร์หรือ archive) เพื่อใช้ rollback
4. แตกชุดติดตั้งใหม่ วาง `formalys-web` ใหม่ตาม package แล้วรัน
   ```bash
   docker compose -p formalys-home up -d --build --wait
   ```
5. ตรวจสุขภาพตามข้อ 2.4 และลงชื่อเข้าใช้ด้วย key เดิม
6. เก็บ backup ไว้จนกว่าจะยืนยันว่า Home instance ใช้งานได้ปกติ

**การ schema เปลี่ยนแปลงอัตโนมัติเมื่อเปิดไฟล์** เวอร์ชันที่ upgrade schema จะอัปเกรดฐานข้อมูลตอนเปิดครั้งแรก (เช่น 0.5 ย้าย schema 4 → 5 และ seed form history) ฐานข้อมูลที่ถูกอัปเกรดแล้วเปิดด้วยเวอร์ชันเก่าไม่ได้ ดังนั้นต้อง restore backup ก่อนเสมอ

**ชุด compose ไม่แชร์ข้อมูลกับชุด native** ชุด native เก็บข้อมูลใน `$HOME/.local/share/formalys-home` ส่วนชุดนี้เก็บใน volume ของ Docker การย้ายข้อมูลจาก native มาที่ compose (หรือกลับกัน) เป็นงานแยกต่างหากที่ต้องทำแบบ offline โดยผู้ดูแลเป็นผู้ตัดสินใจ ชุดนี้ไม่ทำให้อัตโนมัติ

---

## 10. การแก้ปัญหาเบื้องต้น

| อาการ | สิ่งที่ควรตรวจ |
|---|---|
| `up --wait` หมดเวลาหรือคอนเทนเนอร์ไม่ healthy | `ps`, แล้ว `logs --tail=200 formalys` ตรวจว่าพอร์ต 18443 ถูกโปรแกรมอื่นใช้อยู่บนโฮสต์หรือไม่ (`ss -ltnp | grep 18443`) |
| `curl` ได้ใบรับรองไม่ถูกต้อง | ใช้ `ca.crt` ที่ดึงจากคอนเทนเนอร์ปัจจุบัน ไม่ใช่ไฟล์จากชุดอื่น และ `--resolve` ตรงกับชื่อ `formalys.test:18443` |
| เบราว์เซอร์แจ้งว่าไม่น่าเชื่อถือ | ตรวจว่า import เฉพาะ `ca.crt` ใน profile ทดสอบ และ hosts มีบรรทัด `127.0.0.1 formalys.test` |
| ข้อมูลหายหรือ key ไม่ตรง | ตรวจว่าใช้ `-p formalys-home` และ `docker volume ls` มี `formalys-home_state` ตัวเดียว ห้ามสร้าง volume ใหม่ทับเอง |
| หลังรีบูตเครื่องบริการไม่ทำงาน | `docker compose -p formalys-home up -d --wait` (ไม่ต้องรัน `init` ซ้ำ) |

---

## 11. ความปลอดภัยและขอบเขต

**ขอบเขตการเข้าถึง**
- บริการใช้ `network_mode: host` และฟังเฉพาะ `127.0.0.1:18443` ไม่มี `ports:` ที่เปิดให้เครือข่าย
- ไม่มีการปิดการตรวจ TLS ในทุกเส้นทาง
- การเข้าถึงจากภายนอกทำได้ผ่าน SSH tunnel ตามหัวข้อ 5 เท่านั้น

**ความลับและ build context**
- `.dockerignore` และ build context แบบ allowlist ทำให้ไฟล์ key ฐานข้อมูล ใบรับรอง และ backup ไม่ถูกส่งเข้า image
- key ของผู้ออกแบบ (designer key) พิมพ์ออกมาเฉพาะจากคำสั่ง `key` และไม่ถูกบันทึกใน log
- ห้ามนำ `server.key`, designer key, private key ใด ๆ หรือ backup ไปไว้ใน git, ticket, chat หรือไฟล์ที่ซิงก์

**สิทธิ์และการแยกข้อมูล**
- คอนเทนเนอร์รันด้วยผู้ใช้ `nonroot` ตัว volume `state` ถูกเตรียมให้ uid นั้นเป็นเจ้าของผ่าน copy-up ตอนสร้าง volume ครั้งแรก
- สิทธิ์ของ Docker (`docker` group) เทียบเท่า root ผู้ที่เข้าถึงเครื่องได้จึงอ่านข้อมูลใน volume ได้ทั้งหมด
- ข้อมูลไม่ได้เข้ารหัสขณะพัก (at rest) ผู้ดูแลเครื่องจึงเป็นผู้มีสิทธิ์เข้าถึงข้อมูลได้เสมอ
- ระบบนี้ไม่ใช่ระบบป้องกันการดัดแปลงโดยเจ้าของเครื่องเอง

**ข้อจำกัด**
- ใช้ข้อมูลสังเคราะห์เท่านั้น
- รองรับหนึ่ง Home instance ต่อโฮสต์ เพราะ origin และพอร์ตคงที่
- ไม่มีการเชื่อมต่อ EMU ไม่มี deploy ออกภายนอก และไม่มีการแจ้งเตือนหรือ monitoring
- ไม่มีการย้ายข้อมูลจากชุด native โดยอัตโนมัติ และไม่มีการต่ออายุใบรับรองโดยอัตโนมัติ

---

## 12. สถานะการตรวจสอบ

ณ การปล่อย 0.6.0 ชุดนี้ตรวจได้เฉพาะส่วนที่ไม่ต้องใช้ Docker daemon ได้แก่ entrypoint ที่ทดสอบจาก path ที่ stage ไว้โดยตรง และการตรวจ `docker compose config` ยังไม่มีการทดสอบ `docker compose up`, `run` และ backup บนเครื่องที่มี Docker daemon จริง ก่อนใช้งานจริงให้ทำขั้นตอนเหล่านี้บนเครื่องทดสอบก่อนเสมอ

---

## 13. การสร้างชุดติดตั้งจากซอร์ส

สำหรับผู้พัฒนาที่จะ build package เอง (รายละเอียดคำสั่งอยู่ที่ root `README.md`)

- ต้องมี `formalys-web` เป็นไบนารีสถิต (static) สำหรับ Linux x86_64 ที่ build จากซอร์สด้วย `--locked`
- ใช้สคริปต์ `scripts/package-compose.sh BINARY VERSION OUTPUT_DIR` เพื่อสร้างโฟลเดอร์ `formalys-compose-0.6.0-linux-x86_64`
- ใช้สคริปต์ `scripts/test-compose.sh ARCHIVE` เพื่อตรวจ package ก่อนนำไปใช้
- ห้ามนำไบนารีหรือ state ที่ build ไว้ในเครื่องพัฒนาไปใส่ใน git
