-- Expand the anime catalog with curated series and characters, add AniList
-- sync metadata/uniqueness, and remove unreferenced placeholder rows so drops
-- roll real anime characters immediately.

ALTER TABLE series
    ADD COLUMN IF NOT EXISTS anilist_media_id INTEGER;

CREATE UNIQUE INDEX IF NOT EXISTS series_anilist_media_id_idx
    ON series (anilist_media_id)
    WHERE anilist_media_id IS NOT NULL;

ALTER TABLE card_templates
    ADD COLUMN IF NOT EXISTS anilist_character_id INTEGER;

CREATE UNIQUE INDEX IF NOT EXISTS card_templates_anilist_character_id_idx
    ON card_templates (anilist_character_id)
    WHERE anilist_character_id IS NOT NULL;

-- Safely remove generated placeholder templates/series that have no active references.
DELETE FROM card_templates t
WHERE t.series_name LIKE 'Catalog Series %'
  AND NOT EXISTS (SELECT 1 FROM card_instances i WHERE i.template_id = t.template_id)
  AND NOT EXISTS (SELECT 1 FROM drop_slots d WHERE d.template_id = t.template_id);

DELETE FROM series s
WHERE s.series_name LIKE 'Catalog Series %'
  AND NOT EXISTS (SELECT 1 FROM card_templates t WHERE t.series_id = s.series_id)
  AND NOT EXISTS (SELECT 1 FROM guild_settings g WHERE g.linked_series_id = s.series_id)
  AND NOT EXISTS (SELECT 1 FROM events e WHERE e.series_id = s.series_id);

CREATE UNIQUE INDEX IF NOT EXISTS card_templates_series_char_lower_idx
    ON card_templates (series_id, lower(character_name));

INSERT INTO series (series_id, series_name) VALUES
    ('c00001', 'Dragon Ball Z'),
    ('c00002', 'Bleach'),
    ('c00003', 'Hunter x Hunter'),
    ('c00004', 'Fullmetal Alchemist: Brotherhood'),
    ('c00005', 'Death Note'),
    ('c00006', 'Chainsaw Man'),
    ('c00007', 'Solo Leveling'),
    ('c00008', 'Code Geass'),
    ('c00009', 'Cowboy Bebop'),
    ('c00010', 'Neon Genesis Evangelion'),
    ('c00011', 'Steins;Gate'),
    ('c00012', 'JoJo''s Bizarre Adventure'),
    ('c00013', 'Tokyo Ghoul'),
    ('c00014', 'Sword Art Online'),
    ('c00015', 'Re:Zero'),
    ('c00016', 'Konosuba'),
    ('c00017', 'One Punch Man'),
    ('c00018', 'Mob Psycho 100'),
    ('c00019', 'Haikyuu!!'),
    ('c00020', 'Blue Lock'),
    ('c00021', 'Vinland Saga'),
    ('c00022', 'Berserk'),
    ('c00023', 'Dandadan'),
    ('c00024', 'Oshi no Ko'),
    ('c00025', 'Kaguya-sama: Love Is War'),
    ('c00026', 'Violet Evergarden'),
    ('c00027', 'Cyberpunk: Edgerunners'),
    ('c00028', 'Fate/stay night'),
    ('c00029', 'Black Clover'),
    ('c00030', 'Fairy Tail'),
    ('c00031', 'Gintama'),
    ('c00032', 'Bocchi the Rock!'),
    ('c00033', 'Mushoku Tensei'),
    ('c00034', 'Overlord'),
    ('c00035', 'That Time I Got Reincarnated as a Slime'),
    ('c00036', 'The Apothecary Diaries'),
    ('c00037', 'Dungeon Meshi'),
    ('c00038', 'Bungo Stray Dogs'),
    ('c00039', 'Tokyo Revengers'),
    ('c00040', 'Dr. Stone'),
    ('c00041', 'Fire Force'),
    ('c00042', 'Soul Eater'),
    ('c00043', 'Gurren Lagann'),
    ('c00044', 'Kill la Kill'),
    ('c00045', 'Sailor Moon'),
    ('c00046', 'Pokemon'),
    ('c00047', 'Yu-Gi-Oh!'),
    ('c00048', 'Inuyasha'),
    ('c00049', 'Yu Yu Hakusho'),
    ('c00050', 'Monster'),
    ('c00051', 'Hellsing'),
    ('c00052', 'Trigun'),
    ('c00053', 'Akira'),
    ('c00054', 'Clannad'),
    ('c00055', 'Your Lie in April'),
    ('c00056', 'Horimiya'),
    ('c00057', 'Fruits Basket'),
    ('c00058', 'Nana'),
    ('c00059', 'Classroom of the Elite'),
    ('c00060', 'Kaiju No. 8')
ON CONFLICT (series_id) DO NOTHING;

INSERT INTO card_templates (character_name, series_id, series_name, base_image_url, rarity_tier, weight) VALUES
    -- Naruto (expanded)
    ('Jiraiya', '086c62', 'Naruto', NULL, 'rare', 180),
    ('Tsunade', '086c62', 'Naruto', NULL, 'rare', 180),
    ('Orochimaru', '086c62', 'Naruto', NULL, 'rare', 180),
    ('Gaara', '086c62', 'Naruto', NULL, 'rare', 180),
    ('Rock Lee', '086c62', 'Naruto', NULL, 'standard', 1000),
    ('Shikamaru Nara', '086c62', 'Naruto', NULL, 'rare', 180),
    ('Neji Hyuga', '086c62', 'Naruto', NULL, 'standard', 1000),
    ('Might Guy', '086c62', 'Naruto', NULL, 'shiny', 40),
    ('Minato Namikaze', '086c62', 'Naruto', NULL, '3d', 12),
    ('Madara Uchiha', '086c62', 'Naruto', NULL, '3d', 12),
    ('Obito Uchiha', '086c62', 'Naruto', NULL, 'shiny', 40),
    ('Pain', '086c62', 'Naruto', NULL, 'shiny', 40),
    ('Konan', '086c62', 'Naruto', NULL, 'rare', 180),
    ('Deidara', '086c62', 'Naruto', NULL, 'standard', 1000),
    ('Kisame Hoshigaki', '086c62', 'Naruto', NULL, 'standard', 1000),
    ('Hashirama Senju', '086c62', 'Naruto', NULL, 'shiny', 40),
    ('Kurama', '086c62', 'Naruto', NULL, 'event', 4),

    -- One Piece (expanded)
    ('Sanji', '1a2b3c', 'One Piece', NULL, 'rare', 180),
    ('Usopp', '1a2b3c', 'One Piece', NULL, 'standard', 1000),
    ('Tony Tony Chopper', '1a2b3c', 'One Piece', NULL, 'rare', 180),
    ('Franky', '1a2b3c', 'One Piece', NULL, 'standard', 1000),
    ('Brook', '1a2b3c', 'One Piece', NULL, 'standard', 1000),
    ('Jinbe', '1a2b3c', 'One Piece', NULL, 'rare', 180),
    ('Portgas D. Ace', '1a2b3c', 'One Piece', NULL, 'shiny', 40),
    ('Shanks', '1a2b3c', 'One Piece', NULL, '3d', 12),
    ('Trafalgar D. Water Law', '1a2b3c', 'One Piece', NULL, 'shiny', 40),
    ('Boa Hancock', '1a2b3c', 'One Piece', NULL, 'rare', 180),
    ('Dracule Mihawk', '1a2b3c', 'One Piece', NULL, 'shiny', 40),
    ('Edward Newgate', '1a2b3c', 'One Piece', NULL, '3d', 12),
    ('Gol D. Roger', '1a2b3c', 'One Piece', NULL, 'event', 4),
    ('Donquixote Doflamingo', '1a2b3c', 'One Piece', NULL, 'shiny', 40),
    ('Charlotte Katakuri', '1a2b3c', 'One Piece', NULL, 'rare', 180),
    ('Yamato', '1a2b3c', 'One Piece', NULL, 'rare', 180),
    ('Sabo', '1a2b3c', 'One Piece', NULL, 'rare', 180),
    ('Buggy', '1a2b3c', 'One Piece', NULL, 'standard', 1000),
    ('Crocodile', '1a2b3c', 'One Piece', NULL, 'rare', 180),

    -- Jujutsu Kaisen (expanded)
    ('Ryomen Sukuna', '4d5e6f', 'Jujutsu Kaisen', NULL, 'event', 4),
    ('Yuta Okkotsu', '4d5e6f', 'Jujutsu Kaisen', NULL, 'shiny', 40),
    ('Maki Zenin', '4d5e6f', 'Jujutsu Kaisen', NULL, 'rare', 180),
    ('Toge Inumaki', '4d5e6f', 'Jujutsu Kaisen', NULL, 'standard', 1000),
    ('Panda', '4d5e6f', 'Jujutsu Kaisen', NULL, 'standard', 1000),
    ('Kento Nanami', '4d5e6f', 'Jujutsu Kaisen', NULL, 'shiny', 40),
    ('Suguru Geto', '4d5e6f', 'Jujutsu Kaisen', NULL, 'shiny', 40),
    ('Toji Fushiguro', '4d5e6f', 'Jujutsu Kaisen', NULL, '3d', 12),
    ('Aoi Todo', '4d5e6f', 'Jujutsu Kaisen', NULL, 'rare', 180),
    ('Choso', '4d5e6f', 'Jujutsu Kaisen', NULL, 'rare', 180),
    ('Mahito', '4d5e6f', 'Jujutsu Kaisen', NULL, 'standard', 1000),
    ('Jogo', '4d5e6f', 'Jujutsu Kaisen', NULL, 'standard', 1000),

    -- Spy x Family (expanded)
    ('Bond Forger', '778899', 'Spy x Family', NULL, 'rare', 180),
    ('Damian Desmond', '778899', 'Spy x Family', NULL, 'standard', 1000),
    ('Becky Blackbell', '778899', 'Spy x Family', NULL, 'standard', 1000),
    ('Yuri Briar', '778899', 'Spy x Family', NULL, 'standard', 1000),
    ('Fiona Frost', '778899', 'Spy x Family', NULL, 'rare', 180),
    ('Sylvia Sherwood', '778899', 'Spy x Family', NULL, 'rare', 180),

    -- Frieren (expanded)
    ('Himmel', 'aa10bb', 'Frieren', NULL, '3d', 12),
    ('Heiter', 'aa10bb', 'Frieren', NULL, 'standard', 1000),
    ('Eisen', 'aa10bb', 'Frieren', NULL, 'standard', 1000),
    ('Sein', 'aa10bb', 'Frieren', NULL, 'standard', 1000),
    ('Flamme', 'aa10bb', 'Frieren', NULL, 'shiny', 40),
    ('Serie', 'aa10bb', 'Frieren', NULL, 'event', 4),
    ('Ubel', 'aa10bb', 'Frieren', NULL, 'rare', 180),
    ('Aura', 'aa10bb', 'Frieren', NULL, 'rare', 180),

    -- Demon Slayer (expanded)
    ('Inosuke Hashibira', 'cc20dd', 'Demon Slayer', NULL, 'rare', 180),
    ('Giyu Tomioka', 'cc20dd', 'Demon Slayer', NULL, 'shiny', 40),
    ('Kyojuro Rengoku', 'cc20dd', 'Demon Slayer', NULL, '3d', 12),
    ('Shinobu Kocho', 'cc20dd', 'Demon Slayer', NULL, 'shiny', 40),
    ('Tengen Uzui', 'cc20dd', 'Demon Slayer', NULL, 'rare', 180),
    ('Muichiro Tokito', 'cc20dd', 'Demon Slayer', NULL, 'rare', 180),
    ('Mitsuri Kanroji', 'cc20dd', 'Demon Slayer', NULL, 'rare', 180),
    ('Sanemi Shinazugawa', 'cc20dd', 'Demon Slayer', NULL, 'rare', 180),
    ('Gyomei Himejima', 'cc20dd', 'Demon Slayer', NULL, 'shiny', 40),
    ('Muzan Kibutsuji', 'cc20dd', 'Demon Slayer', NULL, 'event', 4),
    ('Akaza', 'cc20dd', 'Demon Slayer', NULL, 'shiny', 40),
    ('Kokushibo', 'cc20dd', 'Demon Slayer', NULL, '3d', 12),
    ('Kanao Tsuyuri', 'cc20dd', 'Demon Slayer', NULL, 'standard', 1000),

    -- Attack on Titan (expanded)
    ('Levi Ackerman', 'ee30ff', 'Attack on Titan', NULL, '3d', 12),
    ('Erwin Smith', 'ee30ff', 'Attack on Titan', NULL, 'shiny', 40),
    ('Hange Zoe', 'ee30ff', 'Attack on Titan', NULL, 'rare', 180),
    ('Reiner Braun', 'ee30ff', 'Attack on Titan', NULL, 'rare', 180),
    ('Annie Leonhart', 'ee30ff', 'Attack on Titan', NULL, 'rare', 180),
    ('Jean Kirstein', 'ee30ff', 'Attack on Titan', NULL, 'standard', 1000),
    ('Sasha Braus', 'ee30ff', 'Attack on Titan', NULL, 'standard', 1000),
    ('Historia Reiss', 'ee30ff', 'Attack on Titan', NULL, 'standard', 1000),
    ('Zeke Yeager', 'ee30ff', 'Attack on Titan', NULL, 'shiny', 40),
    ('Ymir Fritz', 'ee30ff', 'Attack on Titan', NULL, 'event', 4),

    -- My Hero Academia (expanded)
    ('All Might', '112233', 'My Hero Academia', NULL, '3d', 12),
    ('Shota Aizawa', '112233', 'My Hero Academia', NULL, 'shiny', 40),
    ('Endeavor', '112233', 'My Hero Academia', NULL, 'rare', 180),
    ('Hawks', '112233', 'My Hero Academia', NULL, 'shiny', 40),
    ('Mirko', '112233', 'My Hero Academia', NULL, 'rare', 180),
    ('Tomura Shigaraki', '112233', 'My Hero Academia', NULL, 'shiny', 40),
    ('Dabi', '112233', 'My Hero Academia', NULL, 'rare', 180),
    ('Himiko Toga', '112233', 'My Hero Academia', NULL, 'rare', 180),
    ('All For One', '112233', 'My Hero Academia', NULL, 'event', 4),
    ('Eijiro Kirishima', '112233', 'My Hero Academia', NULL, 'standard', 1000),
    ('Tsuyu Asui', '112233', 'My Hero Academia', NULL, 'standard', 1000),
    ('Tenya Iida', '112233', 'My Hero Academia', NULL, 'standard', 1000),

    -- Dragon Ball Z
    ('Son Goku', 'c00001', 'Dragon Ball Z', NULL, '3d', 12),
    ('Vegeta', 'c00001', 'Dragon Ball Z', NULL, 'shiny', 40),
    ('Son Gohan', 'c00001', 'Dragon Ball Z', NULL, 'rare', 180),
    ('Piccolo', 'c00001', 'Dragon Ball Z', NULL, 'rare', 180),
    ('Future Trunks', 'c00001', 'Dragon Ball Z', NULL, 'shiny', 40),
    ('Krillin', 'c00001', 'Dragon Ball Z', NULL, 'standard', 1000),
    ('Bulma', 'c00001', 'Dragon Ball Z', NULL, 'standard', 1000),
    ('Frieza', 'c00001', 'Dragon Ball Z', NULL, 'shiny', 40),
    ('Cell', 'c00001', 'Dragon Ball Z', NULL, 'rare', 180),
    ('Majin Buu', 'c00001', 'Dragon Ball Z', NULL, 'rare', 180),
    ('Android 18', 'c00001', 'Dragon Ball Z', NULL, 'rare', 180),
    ('Broly', 'c00001', 'Dragon Ball Z', NULL, 'event', 4),
    ('Beerus', 'c00001', 'Dragon Ball Z', NULL, '3d', 12),
    ('Master Roshi', 'c00001', 'Dragon Ball Z', NULL, 'standard', 1000),

    -- Bleach
    ('Ichigo Kurosaki', 'c00002', 'Bleach', NULL, 'shiny', 40),
    ('Rukia Kuchiki', 'c00002', 'Bleach', NULL, 'rare', 180),
    ('Orihime Inoue', 'c00002', 'Bleach', NULL, 'standard', 1000),
    ('Uryu Ishida', 'c00002', 'Bleach', NULL, 'standard', 1000),
    ('Yasutora Sado', 'c00002', 'Bleach', NULL, 'standard', 1000),
    ('Sosuke Aizen', 'c00002', 'Bleach', NULL, '3d', 12),
    ('Kenpachi Zaraki', 'c00002', 'Bleach', NULL, 'shiny', 40),
    ('Byakuya Kuchiki', 'c00002', 'Bleach', NULL, 'rare', 180),
    ('Toshiro Hitsugaya', 'c00002', 'Bleach', NULL, 'rare', 180),
    ('Kisuke Urahara', 'c00002', 'Bleach', NULL, 'shiny', 40),
    ('Yoruichi Shihoin', 'c00002', 'Bleach', NULL, 'shiny', 40),
    ('Ulquiorra Cifer', 'c00002', 'Bleach', NULL, 'shiny', 40),
    ('Grimmjow Jaegerjaquez', 'c00002', 'Bleach', NULL, 'rare', 180),
    ('Yhwach', 'c00002', 'Bleach', NULL, 'event', 4),

    -- Hunter x Hunter
    ('Gon Freecss', 'c00003', 'Hunter x Hunter', NULL, 'rare', 180),
    ('Killua Zoldyck', 'c00003', 'Hunter x Hunter', NULL, '3d', 12),
    ('Kurapika', 'c00003', 'Hunter x Hunter', NULL, 'shiny', 40),
    ('Leorio Paradinight', 'c00003', 'Hunter x Hunter', NULL, 'standard', 1000),
    ('Hisoka Morow', 'c00003', 'Hunter x Hunter', NULL, 'shiny', 40),
    ('Chrollo Lucilfer', 'c00003', 'Hunter x Hunter', NULL, 'shiny', 40),
    ('Meruem', 'c00003', 'Hunter x Hunter', NULL, 'event', 4),
    ('Isaac Netero', 'c00003', 'Hunter x Hunter', NULL, '3d', 12),
    ('Neferpitou', 'c00003', 'Hunter x Hunter', NULL, 'rare', 180),
    ('Biscuit Krueger', 'c00003', 'Hunter x Hunter', NULL, 'standard', 1000),
    ('Feitan Portor', 'c00003', 'Hunter x Hunter', NULL, 'rare', 180),
    ('Kite', 'c00003', 'Hunter x Hunter', NULL, 'standard', 1000),

    -- Fullmetal Alchemist: Brotherhood
    ('Edward Elric', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, 'shiny', 40),
    ('Alphonse Elric', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, 'rare', 180),
    ('Roy Mustang', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, '3d', 12),
    ('Riza Hawkeye', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, 'rare', 180),
    ('Winry Rockbell', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, 'standard', 1000),
    ('Scar', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, 'rare', 180),
    ('King Bradley', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, 'shiny', 40),
    ('Greed', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, 'rare', 180),
    ('Alex Louis Armstrong', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, 'standard', 1000),
    ('Olivier Mira Armstrong', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, 'rare', 180),
    ('Van Hohenheim', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, 'shiny', 40),
    ('Maes Hughes', 'c00004', 'Fullmetal Alchemist: Brotherhood', NULL, 'standard', 1000),

    -- Death Note
    ('Light Yagami', 'c00005', 'Death Note', NULL, '3d', 12),
    ('L Lawliet', 'c00005', 'Death Note', NULL, '3d', 12),
    ('Ryuk', 'c00005', 'Death Note', NULL, 'shiny', 40),
    ('Misa Amane', 'c00005', 'Death Note', NULL, 'rare', 180),
    ('Near', 'c00005', 'Death Note', NULL, 'standard', 1000),
    ('Mello', 'c00005', 'Death Note', NULL, 'standard', 1000),
    ('Rem', 'c00005', 'Death Note', NULL, 'standard', 1000),

    -- Chainsaw Man
    ('Denji', 'c00006', 'Chainsaw Man', NULL, 'rare', 180),
    ('Power', 'c00006', 'Chainsaw Man', NULL, 'shiny', 40),
    ('Aki Hayakawa', 'c00006', 'Chainsaw Man', NULL, 'rare', 180),
    ('Makima', 'c00006', 'Chainsaw Man', NULL, '3d', 12),
    ('Pochita', 'c00006', 'Chainsaw Man', NULL, 'event', 4),
    ('Reze', 'c00006', 'Chainsaw Man', NULL, 'shiny', 40),
    ('Himeno', 'c00006', 'Chainsaw Man', NULL, 'standard', 1000),
    ('Kobeni Higashiyama', 'c00006', 'Chainsaw Man', NULL, 'standard', 1000),
    ('Kishibe', 'c00006', 'Chainsaw Man', NULL, 'rare', 180),
    ('Asa Mitaka', 'c00006', 'Chainsaw Man', NULL, 'rare', 180),

    -- Solo Leveling
    ('Sung Jinwoo', 'c00007', 'Solo Leveling', NULL, '3d', 12),
    ('Cha Hae-In', 'c00007', 'Solo Leveling', NULL, 'shiny', 40),
    ('Igris', 'c00007', 'Solo Leveling', NULL, 'shiny', 40),
    ('Beru', 'c00007', 'Solo Leveling', NULL, 'event', 4),
    ('Yoo Jinho', 'c00007', 'Solo Leveling', NULL, 'standard', 1000),
    ('Go Gunhee', 'c00007', 'Solo Leveling', NULL, 'rare', 180),
    ('Choi Jong-In', 'c00007', 'Solo Leveling', NULL, 'standard', 1000),
    ('Baek Yoonho', 'c00007', 'Solo Leveling', NULL, 'standard', 1000),

    -- Code Geass
    ('Lelouch Lamperouge', 'c00008', 'Code Geass', NULL, '3d', 12),
    ('C.C.', 'c00008', 'Code Geass', NULL, 'shiny', 40),
    ('Suzaku Kururugi', 'c00008', 'Code Geass', NULL, 'rare', 180),
    ('Kallen Stadtfeld', 'c00008', 'Code Geass', NULL, 'rare', 180),
    ('Shirley Fenette', 'c00008', 'Code Geass', NULL, 'standard', 1000),
    ('Euphemia li Britannia', 'c00008', 'Code Geass', NULL, 'standard', 1000),
    ('Jeremiah Gottwald', 'c00008', 'Code Geass', NULL, 'standard', 1000),

    -- Cowboy Bebop
    ('Spike Spiegel', 'c00009', 'Cowboy Bebop', NULL, '3d', 12),
    ('Faye Valentine', 'c00009', 'Cowboy Bebop', NULL, 'shiny', 40),
    ('Jet Black', 'c00009', 'Cowboy Bebop', NULL, 'rare', 180),
    ('Edward Wong Hau Pepelu Tivrusky IV', 'c00009', 'Cowboy Bebop', NULL, 'rare', 180),
    ('Ein', 'c00009', 'Cowboy Bebop', NULL, 'standard', 1000),
    ('Vicious', 'c00009', 'Cowboy Bebop', NULL, 'rare', 180),

    -- Neon Genesis Evangelion
    ('Shinji Ikari', 'c00010', 'Neon Genesis Evangelion', NULL, 'rare', 180),
    ('Asuka Langley Soryu', 'c00010', 'Neon Genesis Evangelion', NULL, 'shiny', 40),
    ('Rei Ayanami', 'c00010', 'Neon Genesis Evangelion', NULL, 'shiny', 40),
    ('Misato Katsuragi', 'c00010', 'Neon Genesis Evangelion', NULL, 'rare', 180),
    ('Kaworu Nagisa', 'c00010', 'Neon Genesis Evangelion', NULL, '3d', 12),
    ('Gendo Ikari', 'c00010', 'Neon Genesis Evangelion', NULL, 'standard', 1000),
    ('Pen Pen', 'c00010', 'Neon Genesis Evangelion', NULL, 'standard', 1000),

    -- Steins;Gate
    ('Rintaro Okabe', 'c00011', 'Steins;Gate', NULL, '3d', 12),
    ('Kurisu Makise', 'c00011', 'Steins;Gate', NULL, '3d', 12),
    ('Mayuri Shiina', 'c00011', 'Steins;Gate', NULL, 'rare', 180),
    ('Itaru Hashida', 'c00011', 'Steins;Gate', NULL, 'standard', 1000),
    ('Suzuha Amane', 'c00011', 'Steins;Gate', NULL, 'rare', 180),
    ('Luka Urushibara', 'c00011', 'Steins;Gate', NULL, 'standard', 1000),
    ('Faris NyanNyan', 'c00011', 'Steins;Gate', NULL, 'standard', 1000),

    -- JoJo's Bizarre Adventure
    ('Jonathan Joestar', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'standard', 1000),
    ('Joseph Joestar', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'shiny', 40),
    ('Jotaro Kujo', 'c00012', 'JoJo''s Bizarre Adventure', NULL, '3d', 12),
    ('Dio Brando', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'event', 4),
    ('Josuke Higashikata', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'rare', 180),
    ('Yoshikage Kira', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'shiny', 40),
    ('Giorno Giovanna', 'c00012', 'JoJo''s Bizarre Adventure', NULL, '3d', 12),
    ('Bruno Bucciarati', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'shiny', 40),
    ('Jolyne Cujoh', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'rare', 180),
    ('Robert E. O. Speedwagon', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'shiny', 40),
    ('Jean Pierre Polnareff', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'standard', 1000),
    ('Noriaki Kakyoin', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'rare', 180),
    ('Rohan Kishibe', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'rare', 180),
    ('Johnny Joestar', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'shiny', 40),
    ('Gyro Zeppeli', 'c00012', 'JoJo''s Bizarre Adventure', NULL, 'shiny', 40),

    -- Tokyo Ghoul
    ('Ken Kaneki', 'c00013', 'Tokyo Ghoul', NULL, '3d', 12),
    ('Touka Kirishima', 'c00013', 'Tokyo Ghoul', NULL, 'rare', 180),
    ('Juuzou Suzuya', 'c00013', 'Tokyo Ghoul', NULL, 'shiny', 40),
    ('Kishou Arima', 'c00013', 'Tokyo Ghoul', NULL, 'shiny', 40),
    ('Rize Kamishiro', 'c00013', 'Tokyo Ghoul', NULL, 'standard', 1000),
    ('Hideyoshi Nagachika', 'c00013', 'Tokyo Ghoul', NULL, 'standard', 1000),
    ('Eto Yoshimura', 'c00013', 'Tokyo Ghoul', NULL, 'rare', 180),

    -- Sword Art Online
    ('Kirito', 'c00014', 'Sword Art Online', NULL, 'shiny', 40),
    ('Asuna Yuuki', 'c00014', 'Sword Art Online', NULL, 'shiny', 40),
    ('Sinon', 'c00014', 'Sword Art Online', NULL, 'rare', 180),
    ('Alice Zuberg', 'c00014', 'Sword Art Online', NULL, 'rare', 180),
    ('Eugeo', 'c00014', 'Sword Art Online', NULL, 'rare', 180),
    ('Klein', 'c00014', 'Sword Art Online', NULL, 'standard', 1000),
    ('Leafa', 'c00014', 'Sword Art Online', NULL, 'standard', 1000),

    -- Re:Zero
    ('Subaru Natsuki', 'c00015', 'Re:Zero', NULL, 'rare', 180),
    ('Emilia', 'c00015', 'Re:Zero', NULL, 'shiny', 40),
    ('Rem', 'c00015', 'Re:Zero', NULL, '3d', 12),
    ('Ram', 'c00015', 'Re:Zero', NULL, 'rare', 180),
    ('Beatrice', 'c00015', 'Re:Zero', NULL, 'rare', 180),
    ('Reinhard van Astrea', 'c00015', 'Re:Zero', NULL, 'event', 4),
    ('Echidna', 'c00015', 'Re:Zero', NULL, 'shiny', 40),
    ('Otto Suwen', 'c00015', 'Re:Zero', NULL, 'standard', 1000),

    -- Konosuba
    ('Kazuma Satou', 'c00016', 'Konosuba', NULL, 'rare', 180),
    ('Aqua', 'c00016', 'Konosuba', NULL, 'rare', 180),
    ('Megumin', 'c00016', 'Konosuba', NULL, '3d', 12),
    ('Darkness', 'c00016', 'Konosuba', NULL, 'rare', 180),
    ('Yunyun', 'c00016', 'Konosuba', NULL, 'standard', 1000),
    ('Wiz', 'c00016', 'Konosuba', NULL, 'standard', 1000),

    -- One Punch Man
    ('Saitama', 'c00017', 'One Punch Man', NULL, 'event', 4),
    ('Genos', 'c00017', 'One Punch Man', NULL, 'rare', 180),
    ('Tatsumaki', 'c00017', 'One Punch Man', NULL, 'shiny', 40),
    ('Fubuki', 'c00017', 'One Punch Man', NULL, 'rare', 180),
    ('Garou', 'c00017', 'One Punch Man', NULL, '3d', 12),
    ('King', 'c00017', 'One Punch Man', NULL, 'rare', 180),
    ('Mumen Rider', 'c00017', 'One Punch Man', NULL, 'standard', 1000),
    ('Speed-o''-Sound Sonic', 'c00017', 'One Punch Man', NULL, 'standard', 1000),
    ('Bang', 'c00017', 'One Punch Man', NULL, 'rare', 180),

    -- Mob Psycho 100
    ('Shigeo Kageyama', 'c00018', 'Mob Psycho 100', NULL, '3d', 12),
    ('Arataka Reigen', 'c00018', 'Mob Psycho 100', NULL, '3d', 12),
    ('Dimple', 'c00018', 'Mob Psycho 100', NULL, 'standard', 1000),
    ('Ritsu Kageyama', 'c00018', 'Mob Psycho 100', NULL, 'standard', 1000),
    ('Teruki Hanazawa', 'c00018', 'Mob Psycho 100', NULL, 'rare', 180),
    ('Sho Suzuki', 'c00018', 'Mob Psycho 100', NULL, 'standard', 1000),

    -- Haikyuu!!
    ('Shoyo Hinata', 'c00019', 'Haikyuu!!', NULL, 'shiny', 40),
    ('Tobio Kageyama', 'c00019', 'Haikyuu!!', NULL, 'shiny', 40),
    ('Kei Tsukishima', 'c00019', 'Haikyuu!!', NULL, 'rare', 180),
    ('Yu Nishinoya', 'c00019', 'Haikyuu!!', NULL, 'rare', 180),
    ('Toru Oikawa', 'c00019', 'Haikyuu!!', NULL, 'shiny', 40),
    ('Kenma Kozume', 'c00019', 'Haikyuu!!', NULL, 'rare', 180),
    ('Tetsuro Kuroo', 'c00019', 'Haikyuu!!', NULL, 'rare', 180),
    ('Kotaro Bokuto', 'c00019', 'Haikyuu!!', NULL, 'rare', 180),
    ('Daichi Sawamura', 'c00019', 'Haikyuu!!', NULL, 'standard', 1000),
    ('Koshi Sugawara', 'c00019', 'Haikyuu!!', NULL, 'standard', 1000),

    -- Blue Lock
    ('Yoichi Isagi', 'c00020', 'Blue Lock', NULL, 'shiny', 40),
    ('Meguru Bachira', 'c00020', 'Blue Lock', NULL, 'rare', 180),
    ('Seishiro Nagi', 'c00020', 'Blue Lock', NULL, '3d', 12),
    ('Rin Itoshi', 'c00020', 'Blue Lock', NULL, 'shiny', 40),
    ('Sae Itoshi', 'c00020', 'Blue Lock', NULL, '3d', 12),
    ('Hyoma Chigiri', 'c00020', 'Blue Lock', NULL, 'rare', 180),
    ('Shoei Barou', 'c00020', 'Blue Lock', NULL, 'rare', 180),
    ('Michael Kaiser', 'c00020', 'Blue Lock', NULL, 'event', 4),
    ('Reo Mikage', 'c00020', 'Blue Lock', NULL, 'standard', 1000),
    ('Rensuke Kunigami', 'c00020', 'Blue Lock', NULL, 'standard', 1000),

    -- Vinland Saga
    ('Thorfinn', 'c00021', 'Vinland Saga', NULL, '3d', 12),
    ('Askeladd', 'c00021', 'Vinland Saga', NULL, 'shiny', 40),
    ('Thors', 'c00021', 'Vinland Saga', NULL, 'shiny', 40),
    ('Canute', 'c00021', 'Vinland Saga', NULL, 'rare', 180),
    ('Thorkell', 'c00021', 'Vinland Saga', NULL, 'rare', 180),
    ('Einar', 'c00021', 'Vinland Saga', NULL, 'standard', 1000),

    -- Berserk
    ('Guts', 'c00022', 'Berserk', NULL, 'event', 4),
    ('Griffith', 'c00022', 'Berserk', NULL, '3d', 12),
    ('Casca', 'c00022', 'Berserk', NULL, 'shiny', 40),
    ('Skull Knight', 'c00022', 'Berserk', NULL, '3d', 12),
    ('Schierke', 'c00022', 'Berserk', NULL, 'rare', 180),
    ('Puck', 'c00022', 'Berserk', NULL, 'standard', 1000),
    ('Farnese', 'c00022', 'Berserk', NULL, 'standard', 1000),
    ('Serpico', 'c00022', 'Berserk', NULL, 'standard', 1000),
    ('Nosferatu Zodd', 'c00022', 'Berserk', NULL, 'shiny', 40),

    -- Dandadan
    ('Momo Ayase', 'c00023', 'Dandadan', NULL, 'shiny', 40),
    ('Ken Takakura', 'c00023', 'Dandadan', NULL, 'shiny', 40),
    ('Seiko Ayase', 'c00023', 'Dandadan', NULL, 'rare', 180),
    ('Turbo Granny', 'c00023', 'Dandadan', NULL, 'rare', 180),
    ('Aira Shiratori', 'c00023', 'Dandadan', NULL, 'standard', 1000),
    ('Jin Enjoji', 'c00023', 'Dandadan', NULL, 'standard', 1000),

    -- Oshi no Ko
    ('Ai Hoshino', 'c00024', 'Oshi no Ko', NULL, '3d', 12),
    ('Aqua Hoshino', 'c00024', 'Oshi no Ko', NULL, 'rare', 180),
    ('Ruby Hoshino', 'c00024', 'Oshi no Ko', NULL, 'rare', 180),
    ('Kana Arima', 'c00024', 'Oshi no Ko', NULL, 'shiny', 40),
    ('Akane Kurokawa', 'c00024', 'Oshi no Ko', NULL, 'shiny', 40),
    ('MEM-cho', 'c00024', 'Oshi no Ko', NULL, 'standard', 1000),

    -- Kaguya-sama: Love Is War
    ('Kaguya Shinomiya', 'c00025', 'Kaguya-sama: Love Is War', NULL, 'shiny', 40),
    ('Miyuki Shirogane', 'c00025', 'Kaguya-sama: Love Is War', NULL, 'shiny', 40),
    ('Chika Fujiwara', 'c00025', 'Kaguya-sama: Love Is War', NULL, 'rare', 180),
    ('Yu Ishigami', 'c00025', 'Kaguya-sama: Love Is War', NULL, 'shiny', 40),
    ('Ai Hayasaka', 'c00025', 'Kaguya-sama: Love Is War', NULL, '3d', 12),
    ('Miko Iino', 'c00025', 'Kaguya-sama: Love Is War', NULL, 'standard', 1000),

    -- Violet Evergarden
    ('Violet Evergarden', 'c00026', 'Violet Evergarden', NULL, '3d', 12),
    ('Gilbert Bougainvillea', 'c00026', 'Violet Evergarden', NULL, 'rare', 180),
    ('Claudia Hodgins', 'c00026', 'Violet Evergarden', NULL, 'standard', 1000),
    ('Cattleya Baudelaire', 'c00026', 'Violet Evergarden', NULL, 'standard', 1000),
    ('Benedict Blue', 'c00026', 'Violet Evergarden', NULL, 'standard', 1000),

    -- Cyberpunk: Edgerunners
    ('David Martinez', 'c00027', 'Cyberpunk: Edgerunners', NULL, 'shiny', 40),
    ('Lucy', 'c00027', 'Cyberpunk: Edgerunners', NULL, '3d', 12),
    ('Rebecca', 'c00027', 'Cyberpunk: Edgerunners', NULL, 'shiny', 40),
    ('Maine', 'c00027', 'Cyberpunk: Edgerunners', NULL, 'rare', 180),
    ('Kiwi', 'c00027', 'Cyberpunk: Edgerunners', NULL, 'standard', 1000),
    ('Adam Smasher', 'c00027', 'Cyberpunk: Edgerunners', NULL, 'rare', 180),

    -- Fate/stay night
    ('Artoria Pendragon', 'c00028', 'Fate/stay night', NULL, '3d', 12),
    ('Rin Tohsaka', 'c00028', 'Fate/stay night', NULL, 'shiny', 40),
    ('Archer', 'c00028', 'Fate/stay night', NULL, 'shiny', 40),
    ('Shirou Emiya', 'c00028', 'Fate/stay night', NULL, 'rare', 180),
    ('Gilgamesh', 'c00028', 'Fate/stay night', NULL, 'event', 4),
    ('Sakura Matou', 'c00028', 'Fate/stay night', NULL, 'rare', 180),
    ('Cu Chulainn', 'c00028', 'Fate/stay night', NULL, 'rare', 180),
    ('Medusa', 'c00028', 'Fate/stay night', NULL, 'standard', 1000),
    ('Illyasviel von Einzbern', 'c00028', 'Fate/stay night', NULL, 'standard', 1000),
    ('Kiritsugu Emiya', 'c00028', 'Fate/stay night', NULL, 'shiny', 40),

    -- Black Clover
    ('Asta', 'c00029', 'Black Clover', NULL, 'shiny', 40),
    ('Yuno Grinberryall', 'c00029', 'Black Clover', NULL, 'rare', 180),
    ('Noelle Silva', 'c00029', 'Black Clover', NULL, 'rare', 180),
    ('Yami Sukehiro', 'c00029', 'Black Clover', NULL, '3d', 12),
    ('Julius Novachrono', 'c00029', 'Black Clover', NULL, 'shiny', 40),
    ('Mereoleona Vermillion', 'c00029', 'Black Clover', NULL, 'shiny', 40),
    ('Luck Voltia', 'c00029', 'Black Clover', NULL, 'standard', 1000),
    ('Charmy Pappitson', 'c00029', 'Black Clover', NULL, 'standard', 1000),
    ('Nacht Faust', 'c00029', 'Black Clover', NULL, 'rare', 180),

    -- Fairy Tail
    ('Natsu Dragneel', 'c00030', 'Fairy Tail', NULL, 'shiny', 40),
    ('Lucy Heartfilia', 'c00030', 'Fairy Tail', NULL, 'rare', 180),
    ('Erza Scarlet', 'c00030', 'Fairy Tail', NULL, '3d', 12),
    ('Gray Fullbuster', 'c00030', 'Fairy Tail', NULL, 'rare', 180),
    ('Happy', 'c00030', 'Fairy Tail', NULL, 'standard', 1000),
    ('Wendy Marvell', 'c00030', 'Fairy Tail', NULL, 'standard', 1000),
    ('Jellal Fernandes', 'c00030', 'Fairy Tail', NULL, 'rare', 180),
    ('Zeref Dragneel', 'c00030', 'Fairy Tail', NULL, 'shiny', 40),
    ('Laxus Dreyar', 'c00030', 'Fairy Tail', NULL, 'rare', 180),

    -- Gintama
    ('Gintoki Sakata', 'c00031', 'Gintama', NULL, '3d', 12),
    ('Kagura', 'c00031', 'Gintama', NULL, 'shiny', 40),
    ('Shinpachi Shimura', 'c00031', 'Gintama', NULL, 'standard', 1000),
    ('Kotaro Katsura', 'c00031', 'Gintama', NULL, 'rare', 180),
    ('Toshiro Hijikata', 'c00031', 'Gintama', NULL, 'rare', 180),
    ('Sougo Okita', 'c00031', 'Gintama', NULL, 'rare', 180),
    ('Shinsuke Takasugi', 'c00031', 'Gintama', NULL, 'shiny', 40),
    ('Elizabeth', 'c00031', 'Gintama', NULL, 'standard', 1000),

    -- Bocchi the Rock!
    ('Hitori Gotoh', 'c00032', 'Bocchi the Rock!', NULL, '3d', 12),
    ('Nijika Ijichi', 'c00032', 'Bocchi the Rock!', NULL, 'rare', 180),
    ('Ryo Yamada', 'c00032', 'Bocchi the Rock!', NULL, 'shiny', 40),
    ('Ikuyo Kita', 'c00032', 'Bocchi the Rock!', NULL, 'rare', 180),
    ('Kikuri Hiroi', 'c00032', 'Bocchi the Rock!', NULL, 'standard', 1000),

    -- Mushoku Tensei
    ('Rudeus Greyrat', 'c00033', 'Mushoku Tensei', NULL, 'rare', 180),
    ('Roxy Migurdia', 'c00033', 'Mushoku Tensei', NULL, 'shiny', 40),
    ('Sylphiette', 'c00033', 'Mushoku Tensei', NULL, 'rare', 180),
    ('Eris Boreas Greyrat', 'c00033', 'Mushoku Tensei', NULL, 'shiny', 40),
    ('Orsted', 'c00033', 'Mushoku Tensei', NULL, '3d', 12),
    ('Ruijerd Superdia', 'c00033', 'Mushoku Tensei', NULL, 'standard', 1000),

    -- Overlord
    ('Ainz Ooal Gown', 'c00034', 'Overlord', NULL, '3d', 12),
    ('Albedo', 'c00034', 'Overlord', NULL, 'shiny', 40),
    ('Shalltear Bloodfallen', 'c00034', 'Overlord', NULL, 'rare', 180),
    ('Demiurge', 'c00034', 'Overlord', NULL, 'rare', 180),
    ('Sebas Tian', 'c00034', 'Overlord', NULL, 'standard', 1000),
    ('Narberal Gamma', 'c00034', 'Overlord', NULL, 'standard', 1000),

    -- That Time I Got Reincarnated as a Slime
    ('Rimuru Tempest', 'c00035', 'That Time I Got Reincarnated as a Slime', NULL, '3d', 12),
    ('Milim Nava', 'c00035', 'That Time I Got Reincarnated as a Slime', NULL, 'shiny', 40),
    ('Veldora Tempest', 'c00035', 'That Time I Got Reincarnated as a Slime', NULL, 'rare', 180),
    ('Diablo', 'c00035', 'That Time I Got Reincarnated as a Slime', NULL, 'shiny', 40),
    ('Benimaru', 'c00035', 'That Time I Got Reincarnated as a Slime', NULL, 'rare', 180),
    ('Shion', 'c00035', 'That Time I Got Reincarnated as a Slime', NULL, 'standard', 1000),
    ('Shuna', 'c00035', 'That Time I Got Reincarnated as a Slime', NULL, 'standard', 1000),
    ('Ranga', 'c00035', 'That Time I Got Reincarnated as a Slime', NULL, 'standard', 1000),

    -- The Apothecary Diaries
    ('Maomao', 'c00036', 'The Apothecary Diaries', NULL, '3d', 12),
    ('Jinshi', 'c00036', 'The Apothecary Diaries', NULL, 'shiny', 40),
    ('Gyokuyou', 'c00036', 'The Apothecary Diaries', NULL, 'rare', 180),
    ('Lihua', 'c00036', 'The Apothecary Diaries', NULL, 'standard', 1000),
    ('Gaoshun', 'c00036', 'The Apothecary Diaries', NULL, 'standard', 1000),

    -- Dungeon Meshi
    ('Laios Touden', 'c00037', 'Dungeon Meshi', NULL, 'rare', 180),
    ('Marcille Donato', 'c00037', 'Dungeon Meshi', NULL, 'shiny', 40),
    ('Chilchuck Tims', 'c00037', 'Dungeon Meshi', NULL, 'standard', 1000),
    ('Senshi', 'c00037', 'Dungeon Meshi', NULL, 'shiny', 40),
    ('Izutsumi', 'c00037', 'Dungeon Meshi', NULL, 'rare', 180),
    ('Falin Touden', 'c00037', 'Dungeon Meshi', NULL, 'rare', 180),

    -- Bungo Stray Dogs
    ('Osamu Dazai', 'c00038', 'Bungo Stray Dogs', NULL, '3d', 12),
    ('Chuuya Nakahara', 'c00038', 'Bungo Stray Dogs', NULL, 'shiny', 40),
    ('Atsushi Nakajima', 'c00038', 'Bungo Stray Dogs', NULL, 'rare', 180),
    ('Ryunosuke Akutagawa', 'c00038', 'Bungo Stray Dogs', NULL, 'rare', 180),
    ('Ranpo Edogawa', 'c00038', 'Bungo Stray Dogs', NULL, 'rare', 180),
    ('Fyodor Dostoevsky', 'c00038', 'Bungo Stray Dogs', NULL, 'shiny', 40),
    ('Doppo Kunikida', 'c00038', 'Bungo Stray Dogs', NULL, 'standard', 1000),

    -- Tokyo Revengers
    ('Manjiro Sano', 'c00039', 'Tokyo Revengers', NULL, '3d', 12),
    ('Ken Ryuguji', 'c00039', 'Tokyo Revengers', NULL, 'shiny', 40),
    ('Takemichi Hanagaki', 'c00039', 'Tokyo Revengers', NULL, 'standard', 1000),
    ('Chifuyu Matsuno', 'c00039', 'Tokyo Revengers', NULL, 'rare', 180),
    ('Keisuke Baji', 'c00039', 'Tokyo Revengers', NULL, 'rare', 180),
    ('Takashi Mitsuya', 'c00039', 'Tokyo Revengers', NULL, 'standard', 1000),

    -- Dr. Stone
    ('Senku Ishigami', 'c00040', 'Dr. Stone', NULL, '3d', 12),
    ('Gen Asagiri', 'c00040', 'Dr. Stone', NULL, 'shiny', 40),
    ('Kohaku', 'c00040', 'Dr. Stone', NULL, 'rare', 180),
    ('Tsukasa Shishio', 'c00040', 'Dr. Stone', NULL, 'rare', 180),
    ('Chrome', 'c00040', 'Dr. Stone', NULL, 'standard', 1000),
    ('Ryusui Nanami', 'c00040', 'Dr. Stone', NULL, 'rare', 180),
    ('Suika', 'c00040', 'Dr. Stone', NULL, 'standard', 1000),

    -- Fire Force
    ('Shinra Kusakabe', 'c00041', 'Fire Force', NULL, 'shiny', 40),
    ('Arthur Boyle', 'c00041', 'Fire Force', NULL, 'rare', 180),
    ('Benimaru Shinmon', 'c00041', 'Fire Force', NULL, '3d', 12),
    ('Maki Oze', 'c00041', 'Fire Force', NULL, 'rare', 180),
    ('Tamaki Kotatsu', 'c00041', 'Fire Force', NULL, 'standard', 1000),
    ('Akitaru Obi', 'c00041', 'Fire Force', NULL, 'standard', 1000),

    -- Soul Eater
    ('Maka Albarn', 'c00042', 'Soul Eater', NULL, 'shiny', 40),
    ('Soul Evans', 'c00042', 'Soul Eater', NULL, 'rare', 180),
    ('Death the Kid', 'c00042', 'Soul Eater', NULL, 'shiny', 40),
    ('Black Star', 'c00042', 'Soul Eater', NULL, 'rare', 180),
    ('Franken Stein', 'c00042', 'Soul Eater', NULL, 'rare', 180),
    ('Crona', 'c00042', 'Soul Eater', NULL, 'standard', 1000),

    -- Gurren Lagann
    ('Simon', 'c00043', 'Gurren Lagann', NULL, '3d', 12),
    ('Kamina', 'c00043', 'Gurren Lagann', NULL, '3d', 12),
    ('Yoko Littner', 'c00043', 'Gurren Lagann', NULL, 'shiny', 40),
    ('Nia Teppelin', 'c00043', 'Gurren Lagann', NULL, 'rare', 180),
    ('Viral', 'c00043', 'Gurren Lagann', NULL, 'rare', 180),
    ('Boota', 'c00043', 'Gurren Lagann', NULL, 'standard', 1000),

    -- Kill la Kill
    ('Ryuko Matoi', 'c00044', 'Kill la Kill', NULL, '3d', 12),
    ('Satsuki Kiryuin', 'c00044', 'Kill la Kill', NULL, 'shiny', 40),
    ('Mako Mankanshoku', 'c00044', 'Kill la Kill', NULL, 'rare', 180),
    ('Ira Gamagoori', 'c00044', 'Kill la Kill', NULL, 'standard', 1000),
    ('Nonon Jakuzure', 'c00044', 'Kill la Kill', NULL, 'standard', 1000),

    -- Sailor Moon
    ('Usagi Tsukino', 'c00045', 'Sailor Moon', NULL, '3d', 12),
    ('Ami Mizuno', 'c00045', 'Sailor Moon', NULL, 'rare', 180),
    ('Rei Hino', 'c00045', 'Sailor Moon', NULL, 'rare', 180),
    ('Makoto Kino', 'c00045', 'Sailor Moon', NULL, 'rare', 180),
    ('Minako Aino', 'c00045', 'Sailor Moon', NULL, 'rare', 180),
    ('Tuxedo Mask', 'c00045', 'Sailor Moon', NULL, 'shiny', 40),
    ('Luna', 'c00045', 'Sailor Moon', NULL, 'standard', 1000),

    -- Pokemon
    ('Ash Ketchum', 'c00046', 'Pokemon', NULL, '3d', 12),
    ('Pikachu', 'c00046', 'Pokemon', NULL, 'event', 4),
    ('Misty', 'c00046', 'Pokemon', NULL, 'rare', 180),
    ('Brock', 'c00046', 'Pokemon', NULL, 'rare', 180),
    ('Cynthia', 'c00046', 'Pokemon', NULL, 'shiny', 40),
    ('Red', 'c00046', 'Pokemon', NULL, '3d', 12),
    ('Jessie', 'c00046', 'Pokemon', NULL, 'standard', 1000),
    ('James', 'c00046', 'Pokemon', NULL, 'standard', 1000),
    ('Meowth', 'c00046', 'Pokemon', NULL, 'standard', 1000),

    -- Yu-Gi-Oh!
    ('Yami Yugi', 'c00047', 'Yu-Gi-Oh!', NULL, '3d', 12),
    ('Seto Kaiba', 'c00047', 'Yu-Gi-Oh!', NULL, '3d', 12),
    ('Joey Wheeler', 'c00047', 'Yu-Gi-Oh!', NULL, 'rare', 180),
    ('Dark Magician Girl', 'c00047', 'Yu-Gi-Oh!', NULL, 'shiny', 40),
    ('Maximillion Pegasus', 'c00047', 'Yu-Gi-Oh!', NULL, 'standard', 1000),
    ('Yami Marik', 'c00047', 'Yu-Gi-Oh!', NULL, 'rare', 180),

    -- Inuyasha
    ('Inuyasha', 'c00048', 'Inuyasha', NULL, 'shiny', 40),
    ('Kagome Higurashi', 'c00048', 'Inuyasha', NULL, 'rare', 180),
    ('Sesshomaru', 'c00048', 'Inuyasha', NULL, '3d', 12),
    ('Kikyo', 'c00048', 'Inuyasha', NULL, 'rare', 180),
    ('Sango', 'c00048', 'Inuyasha', NULL, 'standard', 1000),
    ('Miroku', 'c00048', 'Inuyasha', NULL, 'standard', 1000),
    ('Shippo', 'c00048', 'Inuyasha', NULL, 'standard', 1000),

    -- Yu Yu Hakusho
    ('Yusuke Urameshi', 'c00049', 'Yu Yu Hakusho', NULL, '3d', 12),
    ('Hiei', 'c00049', 'Yu Yu Hakusho', NULL, 'shiny', 40),
    ('Kurama', 'c00049', 'Yu Yu Hakusho', NULL, 'shiny', 40),
    ('Kazuma Kuwabara', 'c00049', 'Yu Yu Hakusho', NULL, 'rare', 180),
    ('Genkai', 'c00049', 'Yu Yu Hakusho', NULL, 'standard', 1000),
    ('Younger Toguro', 'c00049', 'Yu Yu Hakusho', NULL, 'rare', 180),

    -- Monster
    ('Johan Liebert', 'c00050', 'Monster', NULL, '3d', 12),
    ('Kenzo Tenma', 'c00050', 'Monster', NULL, 'shiny', 40),
    ('Nina Fortner', 'c00050', 'Monster', NULL, 'rare', 180),
    ('Wolfgang Grimmer', 'c00050', 'Monster', NULL, 'shiny', 40),
    ('Heinrich Lunge', 'c00050', 'Monster', NULL, 'standard', 1000),

    -- Hellsing
    ('Alucard', 'c00051', 'Hellsing', NULL, '3d', 12),
    ('Seras Victoria', 'c00051', 'Hellsing', NULL, 'rare', 180),
    ('Integra Fairbrook Wingates Hellsing', 'c00051', 'Hellsing', NULL, 'shiny', 40),
    ('Alexander Anderson', 'c00051', 'Hellsing', NULL, 'rare', 180),

    -- Trigun
    ('Vash the Stampede', 'c00052', 'Trigun', NULL, '3d', 12),
    ('Nicholas D. Wolfwood', 'c00052', 'Trigun', NULL, 'shiny', 40),
    ('Meryl Stryfe', 'c00052', 'Trigun', NULL, 'standard', 1000),
    ('Millions Knives', 'c00052', 'Trigun', NULL, 'rare', 180),

    -- Akira
    ('Shotaro Kaneda', 'c00053', 'Akira', NULL, '3d', 12),
    ('Tetsuo Shima', 'c00053', 'Akira', NULL, 'shiny', 40),
    ('Kei', 'c00053', 'Akira', NULL, 'standard', 1000),

    -- Clannad
    ('Tomoya Okazaki', 'c00054', 'Clannad', NULL, 'rare', 180),
    ('Nagisa Furukawa', 'c00054', 'Clannad', NULL, 'shiny', 40),
    ('Ushio Okazaki', 'c00054', 'Clannad', NULL, '3d', 12),
    ('Kyou Fujibayashi', 'c00054', 'Clannad', NULL, 'standard', 1000),
    ('Tomoyo Sakagami', 'c00054', 'Clannad', NULL, 'standard', 1000),

    -- Your Lie in April
    ('Kaori Miyazono', 'c00055', 'Your Lie in April', NULL, '3d', 12),
    ('Kousei Arima', 'c00055', 'Your Lie in April', NULL, 'shiny', 40),
    ('Tsubaki Sawabe', 'c00055', 'Your Lie in April', NULL, 'standard', 1000),
    ('Ryota Watari', 'c00055', 'Your Lie in April', NULL, 'standard', 1000),

    -- Horimiya
    ('Kyoko Hori', 'c00056', 'Horimiya', NULL, 'shiny', 40),
    ('Izumi Miyamura', 'c00056', 'Horimiya', NULL, 'shiny', 40),
    ('Toru Ishikawa', 'c00056', 'Horimiya', NULL, 'standard', 1000),
    ('Yuki Yoshikawa', 'c00056', 'Horimiya', NULL, 'standard', 1000),

    -- Fruits Basket
    ('Tohru Honda', 'c00057', 'Fruits Basket', NULL, 'shiny', 40),
    ('Kyo Sohma', 'c00057', 'Fruits Basket', NULL, '3d', 12),
    ('Yuki Sohma', 'c00057', 'Fruits Basket', NULL, 'rare', 180),
    ('Shigure Sohma', 'c00057', 'Fruits Basket', NULL, 'standard', 1000),
    ('Momiji Sohma', 'c00057', 'Fruits Basket', NULL, 'standard', 1000),

    -- Nana
    ('Nana Osaki', 'c00058', 'Nana', NULL, '3d', 12),
    ('Nana Komatsu', 'c00058', 'Nana', NULL, 'shiny', 40),
    ('Shinichi Okazaki', 'c00058', 'Nana', NULL, 'rare', 180),
    ('Ren Honjo', 'c00058', 'Nana', NULL, 'rare', 180),

    -- Classroom of the Elite
    ('Kiyotaka Ayanokouji', 'c00059', 'Classroom of the Elite', NULL, '3d', 12),
    ('Suzune Horikita', 'c00059', 'Classroom of the Elite', NULL, 'rare', 180),
    ('Kei Karuizawa', 'c00059', 'Classroom of the Elite', NULL, 'shiny', 40),
    ('Arisu Sakayanagi', 'c00059', 'Classroom of the Elite', NULL, 'rare', 180),
    ('Kakeru Ryuuen', 'c00059', 'Classroom of the Elite', NULL, 'rare', 180),
    ('Honami Ichinose', 'c00059', 'Classroom of the Elite', NULL, 'standard', 1000),

    -- Kaiju No. 8
    ('Kafka Hibino', 'c00060', 'Kaiju No. 8', NULL, 'shiny', 40),
    ('Mina Ashiro', 'c00060', 'Kaiju No. 8', NULL, 'rare', 180),
    ('Reno Ichikawa', 'c00060', 'Kaiju No. 8', NULL, 'standard', 1000),
    ('Kikoru Shinomiya', 'c00060', 'Kaiju No. 8', NULL, 'rare', 180),
    ('Soshiro Hoshina', 'c00060', 'Kaiju No. 8', NULL, '3d', 12)
ON CONFLICT (series_id, lower(character_name)) DO NOTHING;
